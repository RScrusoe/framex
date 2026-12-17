//! The timeline schema. Doc comments here become the descriptions in
//! `framex schema`, so they are written for the agents that read them.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};

/// A framex timeline: everything needed to render one video.
///
/// Units: positions and widths are percent of the frame width/height (0-100);
/// sizes (font size, bar height, thickness) are percent of the frame's shorter
/// side, so one timeline renders well at 16:9, 9:16 or 1:1; times are seconds;
/// colors are "#rrggbb" or "#rrggbbaa". Every key except a track's `type` and
/// its content has a good default, so omit anything you don't need to change.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    /// Optional URL or path of the JSON Schema, for editor autocompletion. Ignored by the renderer.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Free-form note for authors and agents. Ignored by the renderer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub video: Video,
    /// The main audio (voice-over, podcast episode). The video length defaults to its length.
    /// Use either `audio` or `narration`, not both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    /// Spoken narration generated from text by a built-in voice, as an alternative to `audio`.
    /// The voice model downloads on the first render that uses it (~92 MB, cached).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narration: Option<Narration>,
    /// Background music mixed under the main audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<Music>,
    /// Extra font files (.ttf/.otf) to load, relative to the timeline. Use their family name in `font_family`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub font_files: Vec<String>,
    #[serde(default)]
    pub background: Background,
    /// Visual layers, drawn in order (later tracks draw on top).
    #[serde(default)]
    pub tracks: Vec<Track>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FramePreset {
    /// 1920x1080 (16:9): YouTube, podcasts.
    #[default]
    Landscape,
    /// 1080x1920 (9:16): Shorts, Reels, TikTok.
    Portrait,
    /// 1080x1080 (1:1): feed posts.
    Square,
}

impl FramePreset {
    pub fn size(self) -> (u32, u32) {
        match self {
            FramePreset::Landscape => (1920, 1080),
            FramePreset::Portrait => (1080, 1920),
            FramePreset::Square => (1080, 1080),
        }
    }
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Video {
    /// Frame shape. `width_px`/`height_px` override it.
    #[serde(default)]
    pub preset: FramePreset,
    /// Exact frame width in pixels (even number). Overrides `preset`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width_px: Option<u32>,
    /// Exact frame height in pixels (even number). Overrides `preset`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height_px: Option<u32>,
    /// Frames per second, 1-120. Default 30.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames_per_second: Option<u32>,
    /// Video length. Defaults to the length of `audio`. Required when there is no audio.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,
}

impl Video {
    pub fn size(&self) -> (u32, u32) {
        let (w, h) = self.preset.size();
        (self.width_px.unwrap_or(w), self.height_px.unwrap_or(h))
    }

    pub fn fps(&self) -> u32 {
        self.frames_per_second.unwrap_or(30)
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Audio {
    /// Audio file (wav, mp3, m4a, flac, ...), relative to the timeline.
    pub file: String,
    /// 100 = unchanged.
    #[serde(default = "full_volume")]
    pub volume_percent: f32,
}

/// Text spoken by a built-in voice. The simplest form is `{"text": "..."}`;
/// pick a voice style with `preset`, then fine-tune with the raw `kokoro` block.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Narration {
    /// What to say. Sentences get natural pauses. Numbers, years, money and abbreviations are read naturally.
    pub text: String,
    #[serde(default)]
    pub engine: SpeechEngine,
    /// A ready-made voice style. Keys set in `kokoro` override it.
    #[serde(default)]
    pub preset: VoicePreset,
    /// Raw Kokoro settings for full control. Every key is optional and wins over `preset`.
    #[serde(default)]
    pub kokoro: KokoroSettings,
    /// How to say tricky words, matched as whole words ignoring case. The value is either a
    /// respelling (`"Patel": "puh tell"`) or phonemes between slashes (`"Patel": "/pətˈɛl/"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pronunciations: BTreeMap<String, String>,
    /// 100 = unchanged.
    #[serde(default = "full_volume")]
    pub volume_percent: f32,
    /// Silence before the first word, so the video doesn't open mid-sentence.
    #[serde(default = "default_silence_before")]
    pub silence_before_seconds: f64,
    /// Silence after the last word, so the video doesn't cut off abruptly.
    #[serde(default = "default_silence_after")]
    pub silence_after_seconds: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpeechEngine {
    /// Kokoro-82M (Apache-2.0): natural English voices, runs locally on the CPU, faster than realtime.
    #[default]
    Kokoro,
}

/// Ready-made voice styles. Each sets a voice, speed and pause length.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoicePreset {
    /// Warm, natural American female voice (af_heart). The best-rated voice.
    #[default]
    WarmFemale,
    /// Bright, upbeat American female voice (af_bella), slightly faster.
    BrightFemale,
    /// Calm American male voice (am_michael), slightly slower.
    CalmMale,
    /// Deep American male voice (am_fenrir).
    DeepMale,
    /// British female voice (bf_emma).
    BritishFemale,
    /// British male voice (bm_george), slightly slower.
    BritishMale,
    /// Quick, punchy delivery for shorts and reels (af_heart, faster, short pauses).
    FastShorts,
}

/// Raw Kokoro settings. Omitted keys come from `preset`.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KokoroSettings {
    /// One voice by name, or a blend: `[{"voice": "af_heart", "weight": 0.7}, {"voice": "af_bella", "weight": 0.3}]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<KokoroVoice>,
    /// Speaking pace. 1.0 = natural; useful range 0.7-1.4.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    /// Pause inserted between sentences, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_between_sentences_seconds: Option<f32>,
    /// Pronunciation rules. Default: british for voices starting with `b`, otherwise american.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<KokoroAccent>,
    /// Which model file to run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<KokoroModel>,
    /// Pronounce words missing from the dictionary with `espeak-ng` when it is installed
    /// (more accurate than the built-in spelling guess). Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_espeak_if_available: Option<bool>,
    /// CPU threads for the model. Default: chosen automatically (all cores).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
}

/// A single voice name, or a weighted blend of voices.
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum KokoroVoice {
    Name(KokoroVoiceName),
    Blend(Vec<VoiceWeight>),
}

/// Names are checked after the shape is known: inside an untagged enum, serde would replace the
/// "unknown voice ...; use one of ..." message with a generic "did not match any variant".
impl<'de> Deserialize<'de> for KokoroVoice {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct UncheckedWeight {
            voice: String,
            weight: f32,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Unchecked {
            Name(String),
            Blend(Vec<UncheckedWeight>),
        }
        let unchecked = Unchecked::deserialize(d).map_err(|_| {
            serde::de::Error::custom(
                r#"expected a voice name like "af_heart", or a blend like [{"voice": "af_heart", "weight": 0.7}, {"voice": "af_bella", "weight": 0.3}]"#,
            )
        })?;
        Ok(match unchecked {
            Unchecked::Name(name) => KokoroVoice::Name(known_voice(name)?),
            Unchecked::Blend(parts) => KokoroVoice::Blend(
                parts
                    .into_iter()
                    .map(|p| Ok(VoiceWeight { voice: known_voice(p.voice)?, weight: p.weight }))
                    .collect::<std::result::Result<_, D::Error>>()?,
            ),
        })
    }
}

fn known_voice<E: serde::de::Error>(name: String) -> std::result::Result<KokoroVoiceName, E> {
    if crate::tts::kokoro::VOICES.iter().any(|(voice, _)| *voice == name) {
        return Ok(KokoroVoiceName(name));
    }
    let names: Vec<&str> = crate::tts::kokoro::VOICES.iter().map(|(voice, _)| *voice).collect();
    Err(E::custom(format!("unknown voice {name:?}; use one of: {}", names.join(", "))))
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VoiceWeight {
    pub voice: KokoroVoiceName,
    /// Relative share; weights are normalised, so they need not sum to 1.
    pub weight: f32,
}

/// A Kokoro voice name. Prefix: `af`/`am` = American female/male, `bf`/`bm` = British female/male.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct KokoroVoiceName(pub String);

impl<'de> Deserialize<'de> for KokoroVoiceName {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        known_voice(String::deserialize(d)?)
    }
}

impl JsonSchema for KokoroVoiceName {
    fn schema_name() -> Cow<'static, str> {
        "KokoroVoiceName".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let names: Vec<&str> = crate::tts::kokoro::VOICES.iter().map(|(voice, _)| *voice).collect();
        let described: Vec<String> =
            crate::tts::kokoro::VOICES.iter().map(|(voice, about)| format!("{voice}: {about}")).collect();
        json_schema!({
            "type": "string",
            "enum": names,
            "description": format!("Kokoro voice. {}", described.join("; ")),
        })
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KokoroAccent {
    American,
    British,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KokoroModel {
    /// 92 MB, fastest (about 15x faster than realtime). Sounds nearly identical to full_precision.
    #[default]
    Quantized,
    /// 326 MB, reference quality, about 1.5x slower.
    FullPrecision,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Music {
    /// Music file, relative to the timeline.
    pub file: String,
    /// Music loudness relative to its original level. 100 = unchanged.
    #[serde(default = "default_music_volume")]
    pub volume_percent: f32,
    /// Automatically lower the music while the main audio is speaking.
    #[serde(default = "yes")]
    pub duck_under_voice: bool,
    /// Repeat the music if it is shorter than the video.
    #[serde(default = "yes")]
    pub loop_music: bool,
    #[serde(default = "default_music_fade_in")]
    pub fade_in_seconds: f64,
    #[serde(default = "default_music_fade_out")]
    pub fade_out_seconds: f64,
    /// Skip this many seconds at the start of the music file.
    #[serde(default)]
    pub skip_first_seconds: f64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Background {
    /// A flat color.
    Color { color: Color },
    /// A linear gradient between two colors.
    Gradient {
        from_color: Color,
        to_color: Color,
        /// Direction: 0 = left to right, 90 = top to bottom.
        #[serde(default = "default_gradient_angle")]
        angle_degrees: f32,
    },
    /// An image scaled to cover the whole frame.
    Image {
        /// Image file (png, jpg, webp), relative to the timeline.
        file: String,
        /// Darken the image so text on top stays readable: 0 = unchanged, 1 = black.
        #[serde(default)]
        darken: f32,
    },
}

impl Default for Background {
    fn default() -> Self {
        Background::Gradient { from_color: Color::rgb(11, 16, 32), to_color: Color::rgb(28, 16, 51), angle_degrees: 120.0 }
    }
}

/// A point on the frame. Either a named spot or exact percentages.
#[derive(Debug, Clone, Copy, Serialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum Position {
    /// A named spot, kept `margin_percent` away from the frame edges.
    Named(Anchor),
    /// An exact point. The element's `anchor` (default its center) is placed there.
    Exact(ExactPosition),
}

impl Default for Position {
    fn default() -> Self {
        Position::Named(Anchor::Center)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    #[default]
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    const NAMES: &str = "top_left, top, top_right, left, center, right, bottom_left, bottom, bottom_right";

    /// (horizontal, vertical) as 0 = start, 0.5 = middle, 1 = end.
    pub fn fractions(self) -> (f32, f32) {
        match self {
            Anchor::TopLeft => (0.0, 0.0),
            Anchor::Top => (0.5, 0.0),
            Anchor::TopRight => (1.0, 0.0),
            Anchor::Left => (0.0, 0.5),
            Anchor::Center => (0.5, 0.5),
            Anchor::Right => (1.0, 0.5),
            Anchor::BottomLeft => (0.0, 1.0),
            Anchor::Bottom => (0.5, 1.0),
            Anchor::BottomRight => (1.0, 1.0),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExactPosition {
    /// 0 = left edge, 100 = right edge.
    pub x_percent: f32,
    /// 0 = top edge, 100 = bottom edge.
    pub y_percent: f32,
    /// Which point of the element sits at (x_percent, y_percent).
    #[serde(default)]
    pub anchor: Anchor,
}

impl<'de> Deserialize<'de> for Position {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error;
        let value = serde_json::Value::deserialize(d)?;
        match value {
            serde_json::Value::String(s) => Anchor::deserialize(serde_json::Value::String(s.clone()))
                .map(Position::Named)
                .map_err(|_| D::Error::custom(format!("unknown position {s:?}; use one of: {}", Anchor::NAMES))),
            serde_json::Value::Object(_) => ExactPosition::deserialize(value).map(Position::Exact).map_err(|e| {
                D::Error::custom(format!("{e}; exact positions look like {{\"x_percent\": 50, \"y_percent\": 80}}"))
            }),
            other => Err(D::Error::custom(format!(
                "position must be a name ({}) or {{\"x_percent\": .., \"y_percent\": ..}}, got {other}",
                Anchor::NAMES
            ))),
        }
    }
}

impl Position {
    /// Top-left pixel of a `box_w` x `box_h` element placed in a `frame_w` x `frame_h` frame.
    pub fn place(self, box_w: f32, box_h: f32, frame_w: f32, frame_h: f32, margin_percent: f32) -> (f32, f32) {
        let (point_x, point_y, anchor) = match self {
            Position::Named(anchor) => {
                let (fx, fy) = anchor.fractions();
                let (mx, my) = (frame_w * margin_percent / 100.0, frame_h * margin_percent / 100.0);
                (mx + (frame_w - 2.0 * mx) * fx, my + (frame_h - 2.0 * my) * fy, anchor)
            }
            Position::Exact(p) => (p.x_percent / 100.0 * frame_w, p.y_percent / 100.0 * frame_h, p.anchor),
        };
        let (ax, ay) = anchor.fractions();
        (point_x - box_w * ax, point_y - box_h * ay)
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Track {
    /// A titled card that slides in, e.g. "Chapter 2 / Why it matters".
    Chapter(Chapter),
    /// A block of text: titles, headlines, call-outs, quotes.
    Text(Text),
    /// A picture, either positioned in a box or covering the whole frame, with optional slow zoom.
    Image(Image),
    /// Audio-reactive spectrum bars driven by the main audio.
    Waveform(Waveform),
    /// A bar along the top or bottom edge showing how much of the video has played.
    Progress(Progress),
    /// Spoken-word captions with the current word highlighted (karaoke style).
    Captions(Captions),
}

impl Track {
    pub fn kind(&self) -> &'static str {
        match self {
            Track::Chapter(_) => "chapter",
            Track::Text(_) => "text",
            Track::Image(_) => "image",
            Track::Waveform(_) => "waveform",
            Track::Progress(_) => "progress",
            Track::Captions(_) => "captions",
        }
    }

    pub fn span(&self) -> Span {
        match self {
            Track::Chapter(c) => Span::new(c.start_seconds, c.end_seconds),
            Track::Text(t) => Span::new(t.start_seconds, t.end_seconds),
            Track::Image(i) => Span::new(i.start_seconds, i.end_seconds),
            Track::Waveform(w) => Span::new(w.start_seconds, w.end_seconds),
            Track::Progress(_) => Span::default(),
            Track::Captions(c) => Span::new(c.start_seconds, c.end_seconds),
        }
    }
}

/// Visible time range in seconds. Missing bounds mean "from the start" / "until the end".
#[derive(Debug, Clone, Copy, Default)]
pub struct Span {
    pub start: Option<f64>,
    pub end: Option<f64>,
}

impl Span {
    pub fn new(start: Option<f64>, end: Option<f64>) -> Self {
        Span { start, end }
    }

    pub fn resolve(&self, duration: f64) -> (f64, f64) {
        (self.start.unwrap_or(0.0), self.end.unwrap_or(duration))
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChapterAnimation {
    /// Slides in from the left edge and back out.
    #[default]
    SlideIn,
    Fade,
    None,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Chapter {
    /// When it appears. Default: start of the video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    /// When it disappears. Default: end of the video.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
    pub title: String,
    /// Small uppercase line above the title, e.g. "Chapter 2".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_above_title: Option<String>,
    #[serde(default = "top_left")]
    pub position: Position,
    /// Distance from the frame edges for named positions, percent of the frame width/height.
    #[serde(default = "default_chapter_margin")]
    pub margin_percent: f32,
    /// Title size, percent of the frame's shorter side.
    #[serde(default = "default_chapter_font_size")]
    pub font_size_percent: f32,
    /// System font family name, or one loaded via `font_files`. Default: the system sans-serif.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default = "white")]
    pub title_color: Color,
    /// Color of the side stripe and the label above the title.
    #[serde(default = "amber")]
    pub accent_color: Color,
    /// Card fill. Use "#00000000" for no card.
    #[serde(default = "card_fill")]
    pub card_color: Color,
    #[serde(default)]
    pub animation: ChapterAnimation,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TextAnimation {
    /// Fades in while drifting up slightly; fades out the same way.
    #[default]
    FadeUp,
    Fade,
    /// Scales up from slightly smaller with a fade.
    Pop,
    /// Slides in from the left edge.
    SlideIn,
    None,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Text {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
    /// The text. Use "\n" for line breaks; long lines wrap at `max_width_percent`.
    pub text: String,
    #[serde(default)]
    pub position: Position,
    #[serde(default = "default_margin")]
    pub margin_percent: f32,
    /// Percent of the frame's shorter side. 7 ≈ 76px at 1080p.
    #[serde(default = "default_text_font_size")]
    pub font_size_percent: f32,
    /// 100 (thin) to 900 (black). 400 = regular, 700 = bold.
    #[serde(default = "bold")]
    pub font_weight: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default = "white")]
    pub color: Color,
    #[serde(default)]
    pub text_align: TextAlign,
    /// Wrap width, percent of the frame width.
    #[serde(default = "default_text_max_width")]
    pub max_width_percent: f32,
    /// Line spacing as a multiple of the font size.
    #[serde(default = "default_line_height")]
    pub line_height: f32,
    #[serde(default)]
    pub uppercase: bool,
    /// Rounded box behind the text, e.g. "#000000aa". Omit for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<Color>,
    /// Soft drop shadow for readability on busy backgrounds. null for none.
    #[serde(default = "default_shadow")]
    pub shadow_color: Option<Color>,
    #[serde(default)]
    pub animation: TextAnimation,
    /// Length of the enter and exit animation.
    #[serde(default = "default_animation_seconds")]
    pub animation_seconds: f64,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Image {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
    /// Image file (png, jpg, webp), relative to the timeline.
    pub file: String,
    /// Cover the whole frame (cropping overflow) instead of sitting in a box. Ignores position and width.
    #[serde(default)]
    pub fill_frame: bool,
    #[serde(default)]
    pub position: Position,
    #[serde(default = "default_margin")]
    pub margin_percent: f32,
    /// Image width, percent of the frame width. Height follows the image's aspect ratio.
    #[serde(default = "default_image_width")]
    pub width_percent: f32,
    /// Rounded corners, percent of the frame's shorter side.
    #[serde(default)]
    pub corner_radius_percent: f32,
    /// Scale at the start of the span. With `zoom_end` this makes a slow Ken Burns zoom, e.g. 1.0 -> 1.1.
    #[serde(default = "one")]
    pub zoom_start: f32,
    #[serde(default = "one")]
    pub zoom_end: f32,
    /// 0 = invisible, 1 = opaque.
    #[serde(default = "one")]
    pub opacity: f32,
    /// Fade in and out over this many seconds. 0 = hard cut.
    #[serde(default = "default_animation_seconds")]
    pub fade_seconds: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum WaveformStyle {
    /// Bars grow up and down from a center line.
    #[default]
    Mirrored,
    /// Bars grow upward from a baseline.
    FromBottom,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Waveform {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
    #[serde(default)]
    pub position: Position,
    #[serde(default = "default_margin")]
    pub margin_percent: f32,
    /// Total width, percent of the frame width.
    #[serde(default = "default_wave_width")]
    pub width_percent: f32,
    /// Tallest bar, percent of the frame's shorter side.
    #[serde(default = "default_wave_height")]
    pub height_percent: f32,
    /// Number of frequency bands, 4-256.
    #[serde(default = "default_bar_count")]
    pub bar_count: usize,
    #[serde(default = "sky")]
    pub color: Color,
    #[serde(default)]
    pub style: WaveformStyle,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Edge {
    Top,
    #[default]
    Bottom,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Progress {
    #[serde(default = "amber")]
    pub color: Color,
    /// The unfilled part of the bar. Default: `color` at low opacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_color: Option<Color>,
    /// Bar thickness, percent of the frame's shorter side.
    #[serde(default = "default_progress_thickness")]
    pub thickness_percent: f32,
    #[serde(default)]
    pub edge: Edge,
}

/// One spoken word and when it is said.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum WordTiming {
    /// `{"word": "Hello", "start_seconds": 0.1, "end_seconds": 0.4}`
    Object { word: String, start_seconds: f64, end_seconds: f64 },
    /// Compact form: `["Hello", 0.1, 0.4]` = [word, start_seconds, end_seconds].
    Compact(String, f64, f64),
}

impl WordTiming {
    pub fn to_word(&self) -> Word {
        match self {
            WordTiming::Object { word, start_seconds, end_seconds } => (word.clone(), *start_seconds, *end_seconds),
            WordTiming::Compact(w, s, e) => (w.clone(), *s, *e),
        }
    }
}

/// Internal word timing: (word, start seconds, end seconds).
pub type Word = (String, f64, f64);

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CaptionStyle {
    /// A line of words; the word being spoken is highlighted, upcoming words dimmed.
    #[default]
    Karaoke,
    /// A line of words with no per-word highlight.
    Plain,
    /// One word at a time, large and centered. Popular for shorts.
    SingleWord,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Captions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_seconds: Option<f64>,
    /// Source 1 of 5 (set exactly one): the words of `narration`, with exact timings from the voice. Set to true.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_narration: bool,
    /// Source 2 of 5: exact word timings, grouped into lines automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<WordTiming>>,
    /// Source 3 of 5: word timings already grouped into caption lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Vec<WordTiming>>>,
    /// Source 4 of 5: a whisper.cpp JSON transcript (`whisper-cli -ml 1 -sow -oj`) or a JSON array of word timings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words_file: Option<String>,
    /// Source 5 of 5: plain text. Timings are spread across the span by word length (approximate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default)]
    pub style: CaptionStyle,
    #[serde(default = "bottom")]
    pub position: Position,
    /// Distance from the frame edges for named positions. Shorts apps cover the bottom ~15%, so keep it high there.
    #[serde(default = "default_caption_margin")]
    pub margin_percent: f32,
    #[serde(default = "default_caption_font_size")]
    pub font_size_percent: f32,
    #[serde(default = "extra_bold")]
    pub font_weight: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default = "white")]
    pub color: Color,
    /// Color of the word being spoken (karaoke and single_word styles).
    #[serde(default = "amber")]
    pub highlight_color: Color,
    /// Opacity of words not yet spoken, 0-1 (karaoke style).
    #[serde(default = "default_upcoming_opacity")]
    pub upcoming_word_opacity: f32,
    /// Briefly enlarge each word as it is spoken.
    #[serde(default = "yes")]
    pub highlight_pop: bool,
    #[serde(default)]
    pub uppercase: bool,
    /// Wrap width, percent of the frame width.
    #[serde(default = "default_caption_max_width")]
    pub max_width_percent: f32,
    /// Start a new caption line after about this many characters (also breaks at pauses and sentence ends).
    #[serde(default = "default_caption_max_chars")]
    pub max_characters_per_line: usize,
    /// Rounded box behind each caption line, e.g. "#00000099". Omit for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_color: Option<Color>,
    /// Soft drop shadow for readability. null for none.
    #[serde(default = "default_shadow")]
    pub shadow_color: Option<Color>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    pub fn skia(self) -> tiny_skia::Color {
        tiny_skia::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }

    pub fn with_alpha(self, factor: f32) -> Self {
        Color { a: (self.a as f32 * factor.clamp(0.0, 1.0)).round() as u8, ..self }
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        parse_hex(&s).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "invalid color {s:?}: use \"#rrggbb\" or \"#rrggbbaa\" (aa = opacity, 00 transparent .. ff opaque)"
            ))
        })
    }
}

impl Serialize for Color {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let hex = if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        };
        s.serialize_str(&hex)
    }
}

impl JsonSchema for Color {
    fn schema_name() -> Cow<'static, str> {
        "Color".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "pattern": "^#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})$",
            "description": "\"#rrggbb\", or \"#rrggbbaa\" where aa is opacity (00 transparent, ff opaque).",
            "examples": ["#f59e0b", "#00000099"]
        })
    }
}

fn parse_hex(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    match hex.len() {
        6 => Some(Color { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: 255 }),
        8 => Some(Color { r: byte(0)?, g: byte(2)?, b: byte(4)?, a: byte(6)? }),
        _ => None,
    }
}

fn full_volume() -> f32 { 100.0 }
fn default_music_volume() -> f32 { 18.0 }
fn default_music_fade_in() -> f64 { 1.0 }
fn default_music_fade_out() -> f64 { 2.5 }
fn yes() -> bool { true }
fn one() -> f32 { 1.0 }
fn default_gradient_angle() -> f32 { 90.0 }
fn top_left() -> Position { Position::Named(Anchor::TopLeft) }
fn bottom() -> Position { Position::Named(Anchor::Bottom) }
fn default_margin() -> f32 { 5.0 }
fn default_chapter_margin() -> f32 { 6.0 }
fn default_chapter_font_size() -> f32 { 6.0 }
fn default_text_font_size() -> f32 { 7.0 }
fn bold() -> u16 { 700 }
fn extra_bold() -> u16 { 800 }
fn default_text_max_width() -> f32 { 85.0 }
fn default_line_height() -> f32 { 1.2 }
fn default_shadow() -> Option<Color> { Some(Color { r: 0, g: 0, b: 0, a: 140 }) }
fn default_animation_seconds() -> f64 { 0.35 }
fn default_image_width() -> f32 { 50.0 }
fn default_wave_width() -> f32 { 60.0 }
fn default_wave_height() -> f32 { 20.0 }
fn default_bar_count() -> usize { 48 }
fn default_progress_thickness() -> f32 { 0.8 }
fn default_caption_margin() -> f32 { 12.0 }
fn default_caption_font_size() -> f32 { 6.0 }
fn default_upcoming_opacity() -> f32 { 0.55 }
fn default_caption_max_width() -> f32 { 86.0 }
fn default_caption_max_chars() -> usize { 32 }
fn default_silence_before() -> f64 { 0.3 }
fn default_silence_after() -> f64 { 0.8 }
fn white() -> Color { Color::rgb(255, 255, 255) }
fn amber() -> Color { Color::rgb(245, 158, 11) }
fn sky() -> Color { Color::rgb(125, 211, 252) }
fn card_fill() -> Color { Color { r: 15, g: 23, b: 42, a: 210 } }

/// A parsed timeline plus the directory its relative paths resolve against.
pub struct Loaded {
    pub timeline: Timeline,
    pub base_dir: PathBuf,
    /// Word timings of the synthesised `narration`, for captions with `from_narration`.
    pub narration_words: Vec<Word>,
}

impl Loaded {
    pub fn resolve(&self, file: &str) -> PathBuf {
        self.base_dir.join(file)
    }
}

/// Parses a timeline. `//` and `/* */` comments are allowed (JSONC).
pub fn load(path: &Path) -> Result<Loaded> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let timeline = parse(&raw).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    let base_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(Loaded { timeline, base_dir, narration_words: Vec::new() })
}

pub fn parse(raw: &str) -> Result<Timeline> {
    let without_comments = json_comments::StripComments::new(raw.as_bytes());
    let de = &mut serde_json::Deserializer::from_reader(without_comments);
    serde_path_to_error::deserialize(de).map_err(|e| {
        let at = e.path().to_string();
        anyhow::anyhow!("at `{at}`: {}", e.into_inner())
    })
}

pub fn json_schema() -> String {
    let schema = schemars::schema_for!(Timeline);
    serde_json::to_string_pretty(&schema).expect("schema serialises")
}

/// Checks that parse-time typing can't express. Returns every problem, not just the first.
pub fn validate(loaded: &Loaded, duration: f64) -> Result<()> {
    let problems = problems(loaded, duration);
    if problems.is_empty() {
        return Ok(());
    }
    bail!("timeline has {} problem(s):\n  - {}", problems.len(), problems.join("\n  - "))
}

pub fn problems(loaded: &Loaded, duration: f64) -> Vec<String> {
    let t = &loaded.timeline;
    let mut problems = Vec::new();
    let (width, height) = t.video.size();
    if width < 16 || height < 16 || width % 2 == 1 || height % 2 == 1 {
        problems.push(format!("video: width_px/height_px must be even and >= 16 (got {width}x{height})"));
    }
    if !(1..=120).contains(&t.video.fps()) {
        problems.push(format!("video.frames_per_second must be 1-120 (got {})", t.video.fps()));
    }
    if t.audio.is_some() && t.narration.is_some() {
        problems.push("use either `audio` or `narration`, not both".into());
    }
    if let Some(n) = &t.narration {
        if n.text.trim().is_empty() {
            problems.push("narration.text is empty".into());
        }
        if let Some(speed) = n.kokoro.speed
            && !(0.5..=2.0).contains(&speed)
        {
            problems.push(format!("narration.kokoro.speed must be 0.5-2.0 (got {speed})"));
        }
        if let Some(KokoroVoice::Blend(parts)) = &n.kokoro.voice
            && (parts.is_empty() || parts.iter().any(|p| p.weight < 0.0) || parts.iter().all(|p| p.weight == 0.0))
        {
            problems.push("narration.kokoro.voice: a blend needs at least one voice and non-negative weights, not all zero".into());
        }
    }
    let mut check_file = |label: String, file: &str| {
        if !loaded.resolve(file).is_file() {
            problems.push(format!("{label}: file not found: {}", loaded.resolve(file).display()));
        }
    };
    if let Some(a) = &t.audio {
        check_file("audio.file".into(), &a.file);
    }
    if let Some(m) = &t.music {
        check_file("music.file".into(), &m.file);
    }
    for (i, f) in t.font_files.iter().enumerate() {
        check_file(format!("font_files[{i}]"), f);
    }
    if let Background::Image { file, .. } = &t.background {
        check_file("background.file".into(), file);
    }
    for (i, track) in t.tracks.iter().enumerate() {
        let label = format!("tracks[{i}] ({})", track.kind());
        match track {
            Track::Image(img) => check_file(format!("{label}.file"), &img.file),
            Track::Captions(c) => {
                if let Some(f) = &c.words_file {
                    check_file(format!("{label}.words_file"), f);
                }
            }
            _ => {}
        }
    }
    for (i, track) in t.tracks.iter().enumerate() {
        let label = format!("tracks[{i}] ({})", track.kind());
        let (start, end) = track.span().resolve(duration);
        if start >= end {
            problems.push(format!("{label}: start_seconds ({start}) must be before end_seconds ({end})"));
        }
        if start < 0.0 || end > duration + 0.001 {
            problems.push(format!("{label}: {start}s-{end}s is outside the video (0-{duration:.2}s)"));
        }
        match track {
            Track::Captions(c) => {
                let sources =
                    [c.from_narration, c.words.is_some(), c.lines.is_some(), c.words_file.is_some(), c.text.is_some()]
                    .iter()
                    .filter(|s| **s)
                    .count();
                if sources != 1 {
                    problems.push(format!(
                        "{label}: set exactly one of `from_narration`, `words`, `lines`, `words_file`, `text` (found {sources})"
                    ));
                }
                if c.from_narration && t.narration.is_none() {
                    problems.push(format!("{label}: `from_narration` needs a top-level `narration`"));
                }
                let inline = c.words.iter().flatten().chain(c.lines.iter().flatten().flatten()).map(WordTiming::to_word);
                let mut previous_start = f64::MIN;
                for (word, s, e) in inline {
                    if s > e {
                        problems.push(format!("{label}: word {word:?} ends ({e}) before it starts ({s})"));
                    }
                    if s < previous_start {
                        problems.push(format!("{label}: word {word:?} at {s}s is out of order"));
                    }
                    previous_start = s;
                }
            }
            Track::Waveform(w) => {
                if t.audio.is_none() && t.narration.is_none() {
                    problems.push(format!("{label}: needs top-level `audio` or `narration` to react to"));
                }
                if !(4..=256).contains(&w.bar_count) {
                    problems.push(format!("{label}: bar_count must be 4-256 (got {})", w.bar_count));
                }
            }
            Track::Text(x) if !(100..=900).contains(&x.font_weight) => {
                problems.push(format!("{label}: font_weight must be 100-900"));
            }
            _ => {}
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiny_timeline_parses_with_comments() {
        let t = parse(
            r#"{ // a comment
            "audio": { "file": "a.wav" }, /* block */
            "tracks": [ { "type": "captions", "text": "hi there" } ] }"#,
        )
        .unwrap();
        assert_eq!(t.video.size(), (1920, 1080));
        let Track::Captions(c) = &t.tracks[0] else { panic!() };
        assert_eq!(c.position, Position::Named(Anchor::Bottom));
    }

    #[test]
    fn exact_and_named_positions() {
        let t = parse(
            r#"{ "tracks": [
            { "type": "text", "text": "a", "position": { "x_percent": 10, "y_percent": 20, "anchor": "top_left" } },
            { "type": "text", "text": "b", "position": "top_right" } ] }"#,
        )
        .unwrap();
        let Track::Text(a) = &t.tracks[0] else { panic!() };
        assert_eq!(a.position.place(100.0, 50.0, 1000.0, 500.0, 5.0), (100.0, 100.0));
        let Track::Text(b) = &t.tracks[1] else { panic!() };
        assert_eq!(b.position.place(100.0, 50.0, 1000.0, 500.0, 5.0), (850.0, 25.0));
    }

    #[test]
    fn bad_position_explains_options() {
        let err = parse(r#"{ "tracks": [ { "type": "text", "text": "a", "position": "middle" } ] }"#).unwrap_err();
        assert!(err.to_string().contains("bottom_right"), "{err}");
    }

    #[test]
    fn schema_generates() {
        assert!(json_schema().contains("x_percent"));
    }
}
