use std::path::Path;

use anyhow::{Context, Result};
use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap};
use tiny_skia::{FillRule, Pixmap, PixmapPaint, Transform};

use crate::timeline::{Color, TextAlign};

pub struct TextStyle<'a> {
    pub size_px: f32,
    pub weight: u16,
    pub color: Color,
    pub align: TextAlign,
    /// Wrap width in pixels; `None` keeps the text on one line.
    pub max_width_px: Option<f32>,
    pub family: Option<&'a str>,
    pub line_height: f32,
}

/// Decorations baked into a text pixmap once, so frames pay nothing extra for them.
#[derive(Clone, Copy, Default)]
pub struct Effects {
    pub shadow: Option<Color>,
    pub background: Option<Color>,
}

/// A rendered text block. `text_x`/`text_y` locate the glyph box inside
/// `pixmap` (non-zero when padding for a shadow or background was added).
pub struct RenderedText {
    pub pixmap: Pixmap,
    pub text_x: f32,
    pub text_y: f32,
    pub text_width: f32,
    pub text_height: f32,
}

/// Shapes and rasterises text once, up front; frames only composite the resulting pixmaps.
pub struct TextEngine {
    fonts: FontSystem,
    glyphs: SwashCache,
}

impl TextEngine {
    pub fn new() -> Self {
        TextEngine { fonts: FontSystem::new(), glyphs: SwashCache::new() }
    }

    pub fn load_font_file(&mut self, path: &Path) -> Result<()> {
        let data = std::fs::read(path).with_context(|| format!("reading font {}", path.display()))?;
        self.fonts.db_mut().load_font_data(data);
        Ok(())
    }

    /// Text plus optional shadow and background box, in one pixmap.
    pub fn render_decorated(&mut self, text: &str, style: &TextStyle, effects: Effects) -> RenderedText {
        let glyphs = self.render(text, style);
        let (tw, th) = (glyphs.width() as f32, glyphs.height() as f32);
        if effects.shadow.is_none() && effects.background.is_none() {
            return RenderedText { pixmap: glyphs, text_x: 0.0, text_y: 0.0, text_width: tw, text_height: th };
        }
        let size = style.size_px;
        let box_pad = if effects.background.is_some() { (size * 0.4, size * 0.2) } else { (0.0, 0.0) };
        let shadow_offset = size * 0.05;
        let blur_radius = (size * 0.08).max(1.0);
        let shadow_pad = if effects.shadow.is_some() { blur_radius * 2.0 + shadow_offset } else { 0.0 };
        let pad_x = box_pad.0.max(shadow_pad).ceil();
        let pad_y = box_pad.1.max(shadow_pad).ceil();
        let mut canvas =
            Pixmap::new((tw + pad_x * 2.0) as u32, (th + pad_y * 2.0) as u32).expect("text canvas has non-zero size");

        if let Some(bg) = effects.background {
            let (x, y) = (pad_x - box_pad.0, pad_y - box_pad.1);
            let (w, h) = (tw + box_pad.0 * 2.0, th + box_pad.1 * 2.0);
            if let Some(path) = crate::scene::rounded_rect(x, y, w, h, size * 0.25) {
                canvas.fill_path(&path, &crate::scene::solid(bg), FillRule::Winding, Transform::identity(), None);
            }
        }
        if let Some(shadow_color) = effects.shadow {
            let mut shadow = Pixmap::new(canvas.width(), canvas.height()).expect("same size as canvas");
            let tinted = self.render(text, &TextStyle { color: shadow_color, ..*style });
            shadow.draw_pixmap(
                pad_x as i32,
                (pad_y + shadow_offset) as i32,
                tinted.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            box_blur(&mut shadow, blur_radius as usize);
            box_blur(&mut shadow, blur_radius as usize);
            canvas.draw_pixmap(0, 0, shadow.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        canvas.draw_pixmap(pad_x as i32, pad_y as i32, glyphs.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        RenderedText { pixmap: canvas, text_x: pad_x, text_y: pad_y, text_width: tw, text_height: th }
    }

    pub fn render(&mut self, text: &str, style: &TextStyle) -> Pixmap {
        let metrics = Metrics::new(style.size_px, style.size_px * style.line_height);
        let mut buffer = Buffer::new(&mut self.fonts, metrics);
        let mut attrs = Attrs::new();
        attrs.family = style.family.map_or(Family::SansSerif, Family::Name);
        attrs.weight = Weight(style.weight);
        buffer.set_wrap(if style.max_width_px.is_some() { Wrap::WordOrGlyph } else { Wrap::None });
        buffer.set_size(style.max_width_px, None);
        let align = match style.align {
            TextAlign::Left => cosmic_text::Align::Left,
            TextAlign::Center => cosmic_text::Align::Center,
            TextAlign::Right => cosmic_text::Align::Right,
        };
        buffer.set_text(text, &attrs, Shaping::Advanced, Some(align));
        buffer.shape_until_scroll(&mut self.fonts, false);

        let (content_width, line_count) =
            buffer.layout_runs().fold((0.0f32, 0usize), |(w, n), run| (w.max(run.line_w), n + 1));
        // Shrink-wrap wrapped text to its widest line so alignment and backgrounds hug the words.
        let shift = match (style.max_width_px, style.align) {
            (Some(max), TextAlign::Center) => ((max - content_width) / 2.0).max(0.0),
            (Some(max), TextAlign::Right) => (max - content_width).max(0.0),
            _ => 0.0,
        };
        let width = content_width.ceil().max(1.0) as u32;
        let height = (line_count.max(1) as f32 * metrics.line_height).ceil() as u32;
        let mut pixmap = Pixmap::new(width, height).expect("text pixmap has non-zero size");

        let text_color = cosmic_text::Color::rgba(style.color.r, style.color.g, style.color.b, style.color.a);
        let stride = width as i32;
        let shift = shift.round() as i32;
        let data = pixmap.data_mut();
        buffer.draw(&mut self.fonts, &mut self.glyphs, text_color, |x, y, w, h, color| {
            for py in y..y + h as i32 {
                for px in (x - shift)..(x - shift + w as i32) {
                    if px < 0 || py < 0 || px >= stride || py >= height as i32 {
                        continue;
                    }
                    let i = ((py * stride + px) * 4) as usize;
                    blend_over(&mut data[i..i + 4], color.as_rgba());
                }
            }
        });
        pixmap
    }
}

fn blend_over(dst: &mut [u8], [r, g, b, a]: [u8; 4]) {
    if a == 0 {
        return;
    }
    let a = a as u32;
    let inv = 255 - a;
    let premul = |c: u8| (c as u32 * a + 127) / 255;
    dst[0] = (premul(r) + (dst[0] as u32 * inv + 127) / 255) as u8;
    dst[1] = (premul(g) + (dst[1] as u32 * inv + 127) / 255) as u8;
    dst[2] = (premul(b) + (dst[2] as u32 * inv + 127) / 255) as u8;
    dst[3] = (a + (dst[3] as u32 * inv + 127) / 255) as u8;
}

/// Separable box blur on premultiplied RGBA. Two passes approximate a Gaussian.
fn box_blur(pixmap: &mut Pixmap, radius: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (pixmap.width() as usize, pixmap.height() as usize);
    let data = pixmap.data_mut();
    let mut line = Vec::new();
    for horizontal in [true, false] {
        let (outer, inner) = if horizontal { (h, w) } else { (w, h) };
        for o in 0..outer {
            let index = |i: usize| if horizontal { (o * w + i) * 4 } else { (i * w + o) * 4 };
            line.clear();
            line.extend((0..inner).map(|i| {
                let p = index(i);
                [data[p] as u32, data[p + 1] as u32, data[p + 2] as u32, data[p + 3] as u32]
            }));
            let window = (2 * radius + 1) as u32;
            let mut sum = [0u32; 4];
            for px in line.iter().take(radius + 1) {
                for c in 0..4 {
                    sum[c] += px[c];
                }
            }
            for i in 0..inner {
                let p = index(i);
                for c in 0..4 {
                    data[p + c] = (sum[c] / window) as u8;
                }
                if let Some(add) = line.get(i + radius + 1) {
                    for c in 0..4 {
                        sum[c] += add[c];
                    }
                }
                if i >= radius {
                    for c in 0..4 {
                        sum[c] -= line[i - radius][c];
                    }
                }
            }
        }
    }
}
