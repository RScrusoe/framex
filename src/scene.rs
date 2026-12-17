use std::path::Path;

use anyhow::{Context, Result};
use tiny_skia::{
    FillRule, FilterQuality, GradientStop, LinearGradient, Paint, Path as SkPath, PathBuilder, Pattern, Pixmap,
    PixmapPaint, Point, Rect, SpreadMode, Transform,
};

use crate::audio::{self, Samples};
use crate::captions::{self, CaptionLine};
use crate::text::{Effects, RenderedText, TextEngine, TextStyle};
use crate::timeline::{
    self, Background, CaptionStyle, ChapterAnimation, Color, Edge, Loaded, TextAlign, TextAnimation,
    Track, WaveformStyle,
};

/// Everything needed to draw any frame, prepared once. Immutable afterwards,
/// so frames render in parallel.
pub struct Scene {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration: f64,
    background: Pixmap,
    layers: Vec<Layer>,
}

pub struct RenderSize {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Scene {
    pub fn frame_count(&self) -> usize {
        (self.duration * self.fps as f64).ceil() as usize
    }

    pub fn render_frame(&self, frame: usize) -> Pixmap {
        let t = frame as f64 / self.fps as f64;
        let mut canvas = self.background.clone();
        let ctx = FrameCtx { t, frame, width: self.width as f32, duration: self.duration };
        for layer in &self.layers {
            layer.draw(&mut canvas, &ctx);
        }
        canvas
    }
}

struct FrameCtx {
    t: f64,
    frame: usize,
    width: f32,
    duration: f64,
}

#[derive(Clone, Copy)]
enum Motion {
    None,
    Fade,
    FadeUp,
    Pop,
    SlideFromLeft,
    SlideFromRight,
}

struct Timing {
    start: f64,
    end: f64,
    /// Length of the enter and exit animation.
    transition: f64,
}

enum Layer {
    /// A pre-rendered element (text block, chapter card) with an enter/exit motion.
    Sprite { pixmap: Pixmap, x: f32, y: f32, timing: Timing, motion: Motion },
    Image { pixmap: Pixmap, center_x: f32, center_y: f32, base_scale: f32, zoom: (f32, f32), opacity: f32, timing: Timing },
    Waveform { levels: Vec<Vec<f32>>, left: f32, top: f32, width: f32, height: f32, color: Color, style: WaveformStyle, timing: Timing },
    Progress { color: Color, track_color: Color, y: f32, thickness: f32 },
    Captions(CaptionLayer),
}

struct CaptionLayer {
    lines: Vec<PlacedLine>,
    start: f64,
    end: f64,
    style: CaptionStyle,
    upcoming_opacity: f32,
    highlight_pop: bool,
}

struct PlacedLine {
    show_from: f64,
    show_until: f64,
    backdrop: Option<(Rect, Color)>,
    words: Vec<PlacedWord>,
}

/// `x`/`y` are where the word's glyph box goes; the pixmaps carry padding offsets.
struct PlacedWord {
    normal: RenderedText,
    highlight: RenderedText,
    x: f32,
    y: f32,
    start: f64,
    end: f64,
}

pub fn build(loaded: &Loaded, size: &RenderSize, audio_file: Option<&Path>) -> Result<Scene> {
    let tl = &loaded.timeline;
    let samples = match audio_file {
        Some(path) => {
            if !path.is_file() {
                anyhow::bail!("audio.file: file not found: {}", path.display());
            }
            Some(audio::decode(path)?)
        }
        None => None,
    };
    let duration = tl
        .video
        .duration_seconds
        .or_else(|| samples.as_ref().map(Samples::duration))
        .context("video.duration_seconds is required when there is no audio")?;
    timeline::validate(loaded, duration)?;

    let (w, h) = (size.width as f32, size.height as f32);
    let unit = w.min(h) / 100.0;
    let frames = (duration * size.fps as f64).ceil() as usize;
    let mut text = TextEngine::new();
    for font in &tl.font_files {
        text.load_font_file(&loaded.resolve(font))?;
    }
    let mut layers = Vec::with_capacity(tl.tracks.len());

    for track in &tl.tracks {
        let (start, end) = track.span().resolve(duration);
        let layer = match track {
            Track::Chapter(c) => {
                let card = chapter_card(&mut text, c, c.font_size_percent * unit);
                let (x, y) = c.position.place(card.width() as f32, card.height() as f32, w, h, c.margin_percent);
                let motion = match c.animation {
                    ChapterAnimation::SlideIn => slide_from_nearest_edge(x, card.width() as f32, w),
                    ChapterAnimation::Fade => Motion::Fade,
                    ChapterAnimation::None => Motion::None,
                };
                Layer::Sprite { pixmap: card, x, y, timing: Timing { start, end, transition: 0.45 }, motion }
            }
            Track::Text(t) => {
                let content = if t.uppercase { t.text.to_uppercase() } else { t.text.clone() };
                let style = TextStyle {
                    size_px: t.font_size_percent * unit,
                    weight: t.font_weight,
                    color: t.color,
                    align: t.text_align,
                    max_width_px: Some(t.max_width_percent / 100.0 * w),
                    family: t.font_family.as_deref(),
                    line_height: t.line_height,
                };
                let effects = Effects { shadow: t.shadow_color, background: t.background_color };
                let rendered = text.render_decorated(&content, &style, effects);
                let (x, y) = t.position.place(rendered.text_width, rendered.text_height, w, h, t.margin_percent);
                let motion = match t.animation {
                    TextAnimation::FadeUp => Motion::FadeUp,
                    TextAnimation::Fade => Motion::Fade,
                    TextAnimation::Pop => Motion::Pop,
                    TextAnimation::SlideIn => slide_from_nearest_edge(x, rendered.text_width, w),
                    TextAnimation::None => Motion::None,
                };
                Layer::Sprite {
                    x: x - rendered.text_x,
                    y: y - rendered.text_y,
                    pixmap: rendered.pixmap,
                    timing: Timing { start, end, transition: t.animation_seconds },
                    motion,
                }
            }
            Track::Image(i) => {
                let max_zoom = i.zoom_start.max(i.zoom_end).max(1.0);
                let path = loaded.resolve(&i.file);
                let (natural_w, natural_h) =
                    image::image_dimensions(&path).with_context(|| format!("reading image {}", path.display()))?;
                let (natural_w, natural_h) = (natural_w as f32, natural_h as f32);
                let (display_w, center_x, center_y) = if i.fill_frame {
                    let cover = (w / natural_w).max(h / natural_h);
                    (natural_w * cover, w / 2.0, h / 2.0)
                } else {
                    let display_w = i.width_percent / 100.0 * w;
                    let display_h = natural_h * display_w / natural_w;
                    let (x, y) = i.position.place(display_w, display_h, w, h, i.margin_percent);
                    (display_w, x + display_w / 2.0, y + display_h / 2.0)
                };
                // Decode once at the largest size it will be shown, so frames never downscale a huge photo.
                let mut pixmap = load_image(&path, (display_w * max_zoom).ceil() as u32)?;
                let base_scale = display_w / pixmap.width() as f32;
                if i.corner_radius_percent > 0.0 && !i.fill_frame {
                    pixmap = round_corners(&pixmap, i.corner_radius_percent * unit / base_scale);
                }
                Layer::Image {
                    pixmap,
                    center_x,
                    center_y,
                    base_scale,
                    zoom: (i.zoom_start, i.zoom_end),
                    opacity: i.opacity.clamp(0.0, 1.0),
                    timing: Timing { start, end, transition: i.fade_seconds },
                }
            }
            Track::Waveform(wf) => {
                let samples = samples.as_ref().context("waveform needs audio")?;
                let (width, height) = (wf.width_percent / 100.0 * w, wf.height_percent * unit);
                let (left, top) = wf.position.place(width, height, w, h, wf.margin_percent);
                Layer::Waveform {
                    levels: audio::spectrum_bars(samples, size.fps, frames, wf.bar_count),
                    left,
                    top,
                    width,
                    height,
                    color: wf.color,
                    style: wf.style,
                    timing: Timing { start, end, transition: 0.3 },
                }
            }
            Track::Progress(p) => {
                let thickness = p.thickness_percent * unit;
                Layer::Progress {
                    color: p.color,
                    track_color: p.track_color.unwrap_or(Color { a: 50, ..p.color }),
                    y: match p.edge {
                        Edge::Top => 0.0,
                        Edge::Bottom => h - thickness,
                    },
                    thickness,
                }
            }
            Track::Captions(c) => {
                let lines = captions::lines(c, loaded, (start, end))?;
                Layer::Captions(CaptionLayer {
                    lines: place_captions(&mut text, lines, c, w, h, unit),
                    start,
                    end,
                    style: c.style,
                    upcoming_opacity: c.upcoming_word_opacity.clamp(0.0, 1.0),
                    highlight_pop: c.highlight_pop,
                })
            }
        };
        layers.push(layer);
    }

    Ok(Scene {
        width: size.width,
        height: size.height,
        fps: size.fps,
        duration,
        background: background(&tl.background, loaded, size.width, size.height)?,
        layers,
    })
}

fn slide_from_nearest_edge(x: f32, element_w: f32, frame_w: f32) -> Motion {
    if x + element_w / 2.0 > frame_w / 2.0 {
        Motion::SlideFromRight
    } else {
        Motion::SlideFromLeft
    }
}

impl Timing {
    /// 0 outside the span, rising to 1 over `transition` at each end.
    fn presence(&self, t: f64) -> Option<f64> {
        if t < self.start || t >= self.end {
            return None;
        }
        if self.transition <= 0.0 {
            return Some(1.0);
        }
        Some(((t - self.start) / self.transition).min((self.end - t) / self.transition).clamp(0.0, 1.0))
    }
}

impl Layer {
    fn draw(&self, canvas: &mut Pixmap, ctx: &FrameCtx) {
        let t = ctx.t;
        match self {
            Layer::Sprite { pixmap, x, y, timing, motion } => {
                let Some(presence) = timing.presence(t) else { return };
                let eased = ease_out_cubic(presence) as f32;
                let (pw, ph) = (pixmap.width() as f32, pixmap.height() as f32);
                match motion {
                    Motion::None => draw(canvas, pixmap, *x, *y, 1.0, 1.0),
                    Motion::Fade => draw(canvas, pixmap, *x, *y, 1.0, eased),
                    Motion::FadeUp => draw(canvas, pixmap, *x, y + (1.0 - eased) * ph * 0.15, 1.0, eased),
                    Motion::Pop => {
                        let scale = 0.85 + 0.15 * eased;
                        draw(canvas, pixmap, x + pw * (1.0 - scale) / 2.0, y + ph * (1.0 - scale) / 2.0, scale, eased)
                    }
                    Motion::SlideFromLeft => {
                        let offscreen = -(pw + x);
                        draw(canvas, pixmap, x + offscreen * (1.0 - eased), *y, 1.0, eased)
                    }
                    Motion::SlideFromRight => {
                        let offscreen = ctx.width - x;
                        draw(canvas, pixmap, x + offscreen * (1.0 - eased), *y, 1.0, eased)
                    }
                }
            }
            Layer::Image { pixmap, center_x, center_y, base_scale, zoom, opacity, timing } => {
                let Some(presence) = timing.presence(t) else { return };
                let progress = ((t - timing.start) / (timing.end - timing.start)).clamp(0.0, 1.0) as f32;
                let scale = base_scale * (zoom.0 + (zoom.1 - zoom.0) * progress);
                let (iw, ih) = (pixmap.width() as f32 * scale, pixmap.height() as f32 * scale);
                draw(canvas, pixmap, center_x - iw / 2.0, center_y - ih / 2.0, scale, presence as f32 * opacity);
            }
            Layer::Waveform { levels, left, top, width, height, color, style, timing } => {
                let Some(presence) = timing.presence(t) else { return };
                let Some(frame_levels) = levels.get(ctx.frame) else { return };
                let slot = width / frame_levels.len() as f32;
                let bar_w = (slot * 0.62).max(1.0);
                let paint = solid(color.with_alpha(presence as f32));
                for (i, level) in frame_levels.iter().enumerate() {
                    let bar_h = (level * height).max(bar_w);
                    let bx = left + i as f32 * slot + (slot - bar_w) / 2.0;
                    let by = match style {
                        WaveformStyle::Mirrored => top + (height - bar_h) / 2.0,
                        WaveformStyle::FromBottom => top + height - bar_h,
                    };
                    if let Some(path) = rounded_rect(bx, by, bar_w, bar_h, bar_w / 2.0) {
                        canvas.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
                    }
                }
            }
            Layer::Progress { color, track_color, y, thickness } => {
                fill_rect(canvas, 0.0, *y, ctx.width, *thickness, &solid(*track_color));
                let done = (t / ctx.duration).clamp(0.0, 1.0) as f32 * ctx.width;
                fill_rect(canvas, 0.0, *y, done, *thickness, &solid(*color));
            }
            Layer::Captions(c) => c.draw(canvas, t),
        }
    }
}

impl CaptionLayer {
    fn draw(&self, canvas: &mut Pixmap, t: f64) {
        if t < self.start || t >= self.end {
            return;
        }
        let lines = &self.lines;
        let Some(i) = lines.iter().position(|l| t >= l.show_from && t < l.show_until) else { return };
        let line = &lines[i];
        // Fade only into/out of silence; back-to-back lines swap instantly to avoid flicker.
        const FADE: f64 = 0.12;
        let follows_gap = i == 0 || lines[i - 1].show_until < line.show_from - 1e-6;
        let precedes_gap = lines.get(i + 1).is_none_or(|next| next.show_from > line.show_until + 1e-6);
        let fade_in = if follows_gap { (t - line.show_from) / FADE } else { 1.0 };
        let fade_out = if precedes_gap { (line.show_until - t) / FADE } else { 1.0 };
        let alpha = fade_in.min(fade_out).clamp(0.0, 1.0) as f32;
        if let Some((rect, color)) = &line.backdrop {
            let radius = rect.height() * 0.2;
            if let Some(path) = rounded_rect(rect.x(), rect.y(), rect.width(), rect.height(), radius) {
                canvas.fill_path(&path, &solid(color.with_alpha(alpha)), FillRule::Winding, Transform::identity(), None);
            }
        }
        for word in &line.words {
            let speaking = t >= word.start && t < word.end;
            let highlighted = match self.style {
                CaptionStyle::Plain => false,
                CaptionStyle::Karaoke => speaking,
                CaptionStyle::SingleWord => true,
            };
            if highlighted {
                let pop = if self.highlight_pop && speaking {
                    1.0 + 0.08 * (1.0 - ((t - word.start) / 0.15).min(1.0) as f32)
                } else {
                    1.0
                };
                let r = &word.highlight;
                let (cx, cy) = (word.x + r.text_width / 2.0, word.y + r.text_height / 2.0);
                let x = cx - (r.text_x + r.text_width / 2.0) * pop;
                let y = cy - (r.text_y + r.text_height / 2.0) * pop;
                draw(canvas, &r.pixmap, x, y, pop, alpha);
            } else {
                let dim = if self.style == CaptionStyle::Karaoke && t < word.start { self.upcoming_opacity } else { 1.0 };
                let r = &word.normal;
                draw(canvas, &r.pixmap, word.x - r.text_x, word.y - r.text_y, 1.0, alpha * dim);
            }
        }
    }
}

fn place_captions(
    text: &mut TextEngine,
    lines: Vec<CaptionLine>,
    c: &timeline::Captions,
    w: f32,
    h: f32,
    unit: f32,
) -> Vec<PlacedLine> {
    let scale = if c.style == CaptionStyle::SingleWord { 1.6 } else { 1.0 };
    let size_px = c.font_size_percent * unit * scale;
    let max_width = c.max_width_percent / 100.0 * w;
    let space = size_px * 0.28;
    let style = |color| TextStyle {
        size_px,
        weight: c.font_weight,
        color,
        align: TextAlign::Left,
        max_width_px: None,
        family: c.font_family.as_deref(),
        line_height: 1.2,
    };
    let (normal_style, highlight_style) = (style(c.color), style(c.highlight_color));
    let effects = Effects { shadow: c.shadow_color, background: None };

    lines
        .into_iter()
        .map(|line| {
            let rendered: Vec<(RenderedText, RenderedText)> = line
                .words
                .iter()
                .map(|(word, _, _)| {
                    let word = if c.uppercase { word.to_uppercase() } else { word.clone() };
                    (
                        text.render_decorated(&word, &normal_style, effects),
                        text.render_decorated(&word, &highlight_style, effects),
                    )
                })
                .collect();

            let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
            let mut row_width = 0.0f32;
            for (i, (r, _)) in rendered.iter().enumerate() {
                let needed = if row_width > 0.0 { space + r.text_width } else { r.text_width };
                if row_width > 0.0 && row_width + needed > max_width {
                    rows.push(Vec::new());
                    row_width = 0.0;
                }
                row_width += if row_width > 0.0 { space + r.text_width } else { r.text_width };
                rows.last_mut().expect("rows starts non-empty").push(i);
            }

            let row_h = rendered.first().map(|(r, _)| r.text_height).unwrap_or(size_px * 1.2);
            let row_widths: Vec<f32> = rows
                .iter()
                .map(|row| {
                    row.iter().map(|&i| rendered[i].0.text_width).sum::<f32>() + space * row.len().saturating_sub(1) as f32
                })
                .collect();
            let widest = row_widths.iter().copied().fold(0.0f32, f32::max);
            let block_h = row_h * rows.len() as f32;
            let (block_left, block_top) = c.position.place(widest, block_h, w, h, c.margin_percent);
            let mut slots: Vec<Option<(f32, f32)>> = vec![None; rendered.len()];
            for (r, row) in rows.iter().enumerate() {
                let mut x = block_left + (widest - row_widths[r]) / 2.0;
                for &i in row {
                    slots[i] = Some((x, block_top + r as f32 * row_h));
                    x += rendered[i].0.text_width + space;
                }
            }

            let pad = size_px * 0.35;
            let backdrop_rect = Rect::from_xywh(block_left - pad, block_top - pad * 0.5, widest + pad * 2.0, block_h + pad);
            let backdrop = backdrop_rect.zip(c.background_color);

            let words = rendered
                .into_iter()
                .zip(line.words)
                .zip(slots)
                .map(|(((normal, highlight), (_, start, end)), slot)| {
                    let (x, y) = slot.expect("every word is placed in a row");
                    PlacedWord { normal, highlight, x, y, start, end }
                })
                .collect();
            PlacedLine { show_from: line.show_from, show_until: line.show_until, backdrop, words }
        })
        .collect()
}

fn chapter_card(text: &mut TextEngine, c: &timeline::Chapter, size_px: f32) -> Pixmap {
    let style = |size_px, weight, color| TextStyle {
        size_px,
        weight,
        color,
        align: TextAlign::Left,
        max_width_px: None,
        family: c.font_family.as_deref(),
        line_height: 1.2,
    };
    let title_pm = text.render(&c.title, &style(size_px, 800, c.title_color));
    let label_pm = c
        .label_above_title
        .as_ref()
        .map(|label| text.render(&label.to_uppercase(), &style(size_px * 0.45, 700, c.accent_color)));
    let pad = size_px * 0.55;
    let accent_w = size_px * 0.12;
    let gap = size_px * 0.15;
    let label_h = label_pm.as_ref().map(|k| k.height() as f32 + gap).unwrap_or(0.0);
    let content_w = title_pm.width().max(label_pm.as_ref().map(|k| k.width()).unwrap_or(0)) as f32;
    let card_w = (accent_w + pad * 2.0 + content_w).ceil();
    let card_h = (pad * 2.0 + label_h + title_pm.height() as f32).ceil();
    let mut card = Pixmap::new(card_w as u32, card_h as u32).expect("card has non-zero size");

    if let Some(path) = rounded_rect(0.0, 0.0, card_w, card_h, size_px * 0.25) {
        card.fill_path(&path, &solid(c.card_color), FillRule::Winding, Transform::identity(), None);
    }
    fill_rect(&mut card, 0.0, 0.0, accent_w, card_h, &solid(c.accent_color));
    let content_x = accent_w + pad;
    if let Some(k) = &label_pm {
        draw(&mut card, k, content_x, pad, 1.0, 1.0);
    }
    draw(&mut card, &title_pm, content_x, pad + label_h, 1.0, 1.0);
    card
}

fn background(bg: &Background, loaded: &Loaded, width: u32, height: u32) -> Result<Pixmap> {
    let mut pm = Pixmap::new(width, height).context("invalid frame size")?;
    let (w, h) = (width as f32, height as f32);
    match bg {
        Background::Color { color } => pm.fill(color.skia()),
        Background::Gradient { from_color, to_color, angle_degrees } => {
            let rad = angle_degrees.to_radians();
            let (dx, dy) = (rad.cos(), rad.sin());
            let half_len = (w * dx.abs() + h * dy.abs()) / 2.0;
            let (cx, cy) = (w / 2.0, h / 2.0);
            let shader = LinearGradient::new(
                Point::from_xy(cx - dx * half_len, cy - dy * half_len),
                Point::from_xy(cx + dx * half_len, cy + dy * half_len),
                vec![GradientStop::new(0.0, from_color.skia()), GradientStop::new(1.0, to_color.skia())],
                SpreadMode::Pad,
                Transform::identity(),
            );
            let mut paint = Paint::default();
            if let Some(shader) = shader {
                paint.shader = shader;
            } else {
                paint.set_color(from_color.skia());
            }
            fill_rect(&mut pm, 0.0, 0.0, w, h, &paint);
        }
        Background::Image { file, darken } => {
            pm.fill(tiny_skia::Color::BLACK);
            let path = loaded.resolve(file);
            let (nw, nh) = image::image_dimensions(&path).with_context(|| format!("reading image {}", path.display()))?;
            let cover = (w / nw as f32).max(h / nh as f32);
            let img = load_image(&path, (nw as f32 * cover).ceil() as u32)?;
            let scale = (w / img.width() as f32).max(h / img.height() as f32);
            let x = (w - img.width() as f32 * scale) / 2.0;
            let y = (h - img.height() as f32 * scale) / 2.0;
            draw(&mut pm, &img, x, y, scale, 1.0);
            if *darken > 0.0 {
                let overlay = Color { r: 0, g: 0, b: 0, a: (darken.clamp(0.0, 1.0) * 255.0) as u8 };
                fill_rect(&mut pm, 0.0, 0.0, w, h, &solid(overlay));
            }
        }
    }
    Ok(pm)
}

/// Decodes an image, downscaling (high quality) to at most `max_width` pixels wide.
fn load_image(path: &Path, max_width: u32) -> Result<Pixmap> {
    let mut img = image::open(path).with_context(|| format!("decoding image {}", path.display()))?;
    if img.width() > max_width.max(1) {
        let height = (img.height() as u64 * max_width as u64 / img.width() as u64).max(1) as u32;
        img = img.resize_exact(max_width, height, image::imageops::FilterType::CatmullRom);
    }
    let img = img.into_rgba8();
    let (w, h) = img.dimensions();
    let mut data = img.into_raw();
    for px in data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for c in &mut px[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    let size = tiny_skia::IntSize::from_wh(w, h).context("empty image")?;
    Pixmap::from_vec(data, size).context("image buffer size mismatch")
}

fn round_corners(src: &Pixmap, radius: f32) -> Pixmap {
    let mut out = Pixmap::new(src.width(), src.height()).expect("same size as source");
    if let Some(path) = rounded_rect(0.0, 0.0, src.width() as f32, src.height() as f32, radius) {
        let paint = Paint {
            shader: Pattern::new(src.as_ref(), SpreadMode::Pad, FilterQuality::Nearest, 1.0, Transform::identity()),
            anti_alias: true,
            ..Paint::default()
        };
        out.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    out
}

fn draw(canvas: &mut Pixmap, src: &Pixmap, x: f32, y: f32, scale: f32, opacity: f32) {
    if opacity <= 0.0 {
        return;
    }
    let paint = PixmapPaint { opacity: opacity.min(1.0), quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
    let transform = Transform::from_scale(scale, scale).post_translate(x, y);
    canvas.draw_pixmap(0, 0, src.as_ref(), &paint, transform, None);
}

pub(crate) fn solid(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color.skia());
    paint.anti_alias = true;
    paint
}

fn fill_rect(canvas: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, paint: &Paint) {
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        canvas.fill_rect(rect, paint, Transform::identity(), None);
    }
}

pub(crate) fn rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<SkPath> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    if r == 0.0 {
        return Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    // Cubic approximation of a quarter circle.
    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn ease_out_cubic(p: f64) -> f64 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3)
}

