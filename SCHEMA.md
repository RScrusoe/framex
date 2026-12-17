# framex timeline guide

A timeline is one JSON file (`//` and `/* */` comments allowed). framex renders it to an MP4.
This guide explains the ideas and shows examples. **`framex schema` prints the complete JSON
Schema** (every key, type, default and description), generated from the code, so it is
always current.

## The smallest useful timeline

```json
{
  "audio": { "file": "episode.wav" },
  "tracks": [
    { "type": "waveform" },
    { "type": "captions", "words_file": "words.json" }
  ]
}
```

No recording? Let framex speak the text, with captions timed to the voice:

```json
{
  "narration": { "text": "Ancient Rome had fast food. Thermopolia sold hot meals to people on the go." },
  "tracks": [
    { "type": "waveform" },
    { "type": "captions", "from_narration": true }
  ]
}
```

Everything you omit has a good default: 1920x1080, 30 fps, dark gradient background, video
length = audio length, captions at the bottom.

## Units

| Kind | Unit | Example |
|---|---|---|
| positions, widths, margins | percent of frame width/height, 0-100 | `"width_percent": 60` |
| sizes (font, bar height, thickness, corner radius) | percent of the frame's **shorter** side | `"font_size_percent": 7` |
| times | seconds | `"start_seconds": 4.5` |
| colors | `#rrggbb` or `#rrggbbaa` | `"#00000099"` |
| volumes | percent, 100 = unchanged | `"volume_percent": 18` |

Because sizes follow the shorter side, the same timeline renders well at 16:9, 9:16 and 1:1
(`framex render t.json --size 1080x1920`).

## Simple choices, raw overrides

Most options accept a named choice for the common case and raw values for full control.

**Position**: a named spot, kept `margin_percent` away from the edges:
`top_left`, `top`, `top_right`, `left`, `center`, `right`, `bottom_left`, `bottom`, `bottom_right`.

```json
{ "type": "text", "text": "Hello", "position": "top", "margin_percent": 8 }
```

Or an exact point; the element's `anchor` (default `center`) sits on it:

```json
{ "type": "text", "text": "Hello", "position": { "x_percent": 10, "y_percent": 80, "anchor": "bottom_left" } }
```

**Frame size**: `"video": { "preset": "portrait" }` (`landscape` 1920x1080, `portrait`
1080x1920, `square` 1080x1080), or exact `width_px` / `height_px`, which override the preset.

## Top-level keys

| Key | Purpose |
|---|---|
| `video` | `preset`, `width_px`, `height_px`, `frames_per_second`, `duration_seconds` |
| `audio` | main voice/podcast audio: `file`, `volume_percent` |
| `narration` | spoken text from a built-in voice, instead of `audio` (see below) |
| `music` | background music: `file`, `volume_percent` (18), `duck_under_voice` (true), `loop_music` (true), `fade_in_seconds`, `fade_out_seconds`, `skip_first_seconds` |
| `background` | `{"type":"color","color"}`, `{"type":"gradient","from_color","to_color","angle_degrees"}`, `{"type":"image","file","darken"}` |
| `font_files` | extra .ttf/.otf files; use their family name in any `font_family` |
| `tracks` | visual layers, drawn in order (later on top) |
| `note`, `$schema` | ignored by the renderer |

Without `audio`, set `video.duration_seconds`.

## Narration (built-in voice)

`narration` turns text into speech with Kokoro, an open (Apache-2.0) voice model that runs
locally, about 15x faster than realtime. Output may be used commercially. Nothing is
downloaded at install: the 92 MB model downloads on the first render that uses it, to
`~/.cache/framex/models`. Narration is cached, so re-renders don't re-synthesise.

```json
"narration": {
  "text": "Dr. Patel spent $3.50 in 1987.",
  "preset": "calm_male",
  "kokoro": { "speed": 1.05 },
  "pronunciations": { "Patel": "puh tell" }
}
```

- `preset`: `warm_female` (default), `bright_female`, `calm_male`, `deep_male`,
  `british_female`, `british_male`, `fast_shorts`.
- `kokoro`: raw settings; each key you set wins over the preset:
  - `voice`: a name (`af_heart`, `am_michael`, `bf_emma`, ...; `framex models` lists all
    28) or a blend `[{"voice": "af_heart", "weight": 0.7}, {"voice": "af_bella", "weight": 0.3}]`
  - `speed` (1.0 = natural, 0.5-2.0), `pause_between_sentences_seconds`
  - `accent` (`american`, `british`; default follows the voice)
  - `model` (`quantized` 92 MB default, `full_precision` 326 MB)
  - `use_espeak_if_available` (default true), `threads`
- `pronunciations`: whole-word fixes, as a respelling or `/phonemes/`. Words missing from
  the dictionary are reported as warnings; add them here, or install `espeak-ng`.
- `volume_percent`, `silence_before_seconds` (0.3), `silence_after_seconds` (0.8).

Audition a voice without a timeline: `framex speak "Hello there" --preset british_male -o hi.wav`.

## Tracks

Every track has `type`, plus optional `start_seconds` / `end_seconds` (default: whole video).

### `chapter`: a titled card

```json
{ "type": "chapter", "start_seconds": 0, "end_seconds": 4, "label_above_title": "Chapter 1", "title": "Why it matters" }
```

Also: `position` (top_left), `margin_percent`, `font_size_percent`, `font_family`,
`title_color`, `accent_color`, `card_color`, `animation` (`slide_in`, `fade`, `none`).

### `text`: titles, headlines, quotes

```json
{ "type": "text", "text": "One timeline\nevery aspect ratio", "position": "center", "animation": "pop" }
```

Also: `font_size_percent` (7), `font_weight` (100-900, default 700), `font_family`, `color`,
`text_align` (`left`, `center`, `right`), `max_width_percent` (wrap width), `line_height`,
`uppercase`, `background_color` (rounded box), `shadow_color` (default soft black; `null`
for none), `animation` (`fade_up`, `fade`, `pop`, `slide_in`, `none`), `animation_seconds`.

### `image`: pictures and b-roll

```json
{ "type": "image", "file": "broll.jpg", "fill_frame": true, "zoom_start": 1.0, "zoom_end": 1.1 }
{ "type": "image", "file": "logo.png", "position": "top_right", "width_percent": 12 }
```

Also: `corner_radius_percent`, `opacity`, `fade_seconds`.

### `waveform`: audio-reactive spectrum bars (needs `audio` or `narration`)

```json
{ "type": "waveform", "position": "center", "width_percent": 60, "height_percent": 20, "bar_count": 48 }
```

Also: `color`, `style` (`mirrored`, `from_bottom`).

### `progress`: playback bar on an edge

```json
{ "type": "progress", "color": "#f59e0b", "edge": "bottom" }
```

Also: `track_color`, `thickness_percent`.

### `captions`: spoken words with the current word highlighted

Set **exactly one** source:

| Source | Use when |
|---|---|
| `from_narration` | `true` to caption the `narration` with exact timings from the voice |
| `words` | you have exact timings: `[["Hello", 0.1, 0.4], ...]` or `[{"word", "start_seconds", "end_seconds"}, ...]` |
| `lines` | you want to control line breaks yourself: an array of `words` arrays |
| `words_file` | a whisper.cpp transcript (`whisper-cli -ml 1 -sow -oj`) or a JSON array of word timings |
| `text` | no timings; spread across the track's span by word length (approximate) |

```json
{ "type": "captions", "words_file": "words.json", "style": "karaoke", "position": "bottom" }
```

`style`: `karaoke` (default; spoken word highlighted, upcoming words dimmed), `plain`,
`single_word` (one big word at a time, popular for shorts).
Also: `margin_percent` (12; shorts apps cover the bottom ~15%), `font_size_percent`,
`font_weight`, `font_family`, `color`, `highlight_color`, `upcoming_word_opacity`,
`highlight_pop`, `uppercase`, `max_width_percent`, `max_characters_per_line`,
`background_color`, `shadow_color`.

## Errors

Unknown keys are rejected, so typos never pass silently. Errors name the JSON path and the
accepted values, e.g.:

```
error: t.json: at `tracks[0]`: unknown position "middle"; use one of: top_left, top, ...
```

`framex validate t.json --json` and `framex render t.json --json` print a JSON result on
stdout: `{"ok": true, ...}` or `{"ok": false, "error": "..."}`.
