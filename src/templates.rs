use clap::ValueEnum;
use serde_json::json;

#[derive(Clone, Copy, ValueEnum)]
pub enum Template {
    /// 16:9 episode: gradient, chapter card, spectrum bars, captions, progress.
    Podcast,
    /// 9:16 short: big captions centred, title on top.
    Short,
    /// 16:9 explainer: headline text cards over b-roll images.
    Explainer,
}

pub fn render(template: Template, audio: Option<&str>, title: &str) -> String {
    let audio_file = audio.unwrap_or("audio.wav");
    let timeline = match template {
        Template::Podcast => json!({
            "video": { "preset": "landscape" },
            "audio": { "file": audio_file },
            "tracks": [
                { "type": "chapter", "end_seconds": 4.0, "label_above_title": "Chapter 1", "title": title },
                { "type": "waveform", "position": "center" },
                { "type": "captions", "words_file": "words.json" },
                { "type": "progress" }
            ]
        }),
        Template::Short => json!({
            "video": { "preset": "portrait" },
            "audio": { "file": audio_file },
            "background": { "type": "gradient", "from_color": "#111827", "to_color": "#3b0764" },
            "tracks": [
                { "type": "text", "text": title, "position": "top", "margin_percent": 10, "font_size_percent": 8 },
                { "type": "waveform", "position": { "x_percent": 50, "y_percent": 35 }, "width_percent": 80, "height_percent": 14, "bar_count": 32, "color": "#c4b5fd" },
                { "type": "captions", "words_file": "words.json", "position": "center", "font_size_percent": 9, "max_characters_per_line": 18 },
                { "type": "progress", "color": "#a78bfa" }
            ]
        }),
        Template::Explainer => json!({
            "video": { "preset": "landscape" },
            "audio": { "file": audio_file },
            "background": { "type": "color", "color": "#0f172a" },
            "tracks": [
                { "type": "image", "file": "broll-1.jpg", "fill_frame": true, "end_seconds": 6.0, "zoom_end": 1.08 },
                { "type": "text", "text": title, "start_seconds": 0.3, "end_seconds": 5.5, "font_size_percent": 9 },
                { "type": "captions", "words_file": "words.json", "background_color": "#000000aa" },
                { "type": "progress" }
            ]
        }),
    };
    serde_json::to_string_pretty(&timeline).expect("static JSON serialises") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_parse_as_timelines() {
        for t in [Template::Podcast, Template::Short, Template::Explainer] {
            let json = render(t, None, "Hello");
            let parsed: Result<crate::timeline::Timeline, _> = serde_json::from_str(&json);
            assert!(parsed.is_ok(), "{:?}", parsed.err());
        }
    }
}
