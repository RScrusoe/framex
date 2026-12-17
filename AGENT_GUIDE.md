# framex: guide for AI agents

You are an AI agent. This file is everything you need to install framex and make videos or
voice-overs with it. framex is a CLI: you write a JSON timeline, framex renders an MP4.

## 1. Install (once)

```bash
curl -fsSL https://raw.githubusercontent.com/RScrusoe/framex/main/install.sh | sh   # macOS + Linux
framex --version
ffmpeg -version | head -1    # required; macOS: brew install ffmpeg, Ubuntu: sudo apt install ffmpeg
```

- The binary goes to `~/.local/bin` (`FRAMEX_INSTALL_DIR` overrides). Add it to PATH if told to.
- Windows or another platform: download a zip from
  https://github.com/RScrusoe/framex/releases/latest, or `cargo install --git https://github.com/RScrusoe/framex`.
- Optional: `espeak-ng` improves pronunciation of rare words; `whisper-cpp` makes word-exact
  captions for audio the user recorded.
- The built-in voice downloads its files (~120 MB, one time) on first use, to
  `~/.cache/framex/models`. To do it up front: `framex models --download`.

## 2. Workflow (follow it every time)

1. `framex guide` once: prints every concept, key and example. `framex schema` prints the JSON
   Schema (exact types, defaults, descriptions) if you need precision.
2. Write `timeline.json` (comments with `//` are allowed). File paths are relative to it.
3. `framex validate timeline.json --json`, then fix every error it lists. Repeat until `"ok": true`.
4. `framex still timeline.json --at 3 -o check.png`, then look at the PNG if you can view
   images. Check a few moments: titles, captions, end.
5. `framex render timeline.json -o video.mp4 --json`. For fast drafts add `--preview`.
6. Report the output path to the user.

All commands with `--json` print one JSON object on stdout: `{"ok": true, ...}` or
`{"ok": false, "error": "..."}`. Errors name the JSON path and the accepted values, so read
the error and fix that key. Progress and warnings go to stderr.

## 3. Rules that prevent most mistakes

- Unknown keys are errors. Use only keys from `framex guide` / `framex schema`.
- Units: positions and widths are **percent of the frame** (0-100); sizes (fonts, bars) are
  **percent of the frame's shorter side**; times are **seconds**; colors are `#rrggbb` or
  `#rrggbbaa`.
- Video length = the audio or narration length. With neither, set `video.duration_seconds`.
- Use `narration` (built-in voice) **or** `audio` (an existing file), not both.
- Each `captions` track takes exactly one source: `from_narration`, `words`, `lines`,
  `words_file`, or `text`.
- Named choices for common cases (`"position": "top"`, `"preset": "portrait"`); raw values
  for control (`"position": {"x_percent": 10, "y_percent": 80}`). Raw wins.
- Tracks draw in order; later tracks are on top. `start_seconds` / `end_seconds` limit a track.

## 4. Recipes

### Narrated short (YouTube Shorts, Instagram Reels, TikTok)

```jsonc
{
  "video": { "preset": "portrait" },                       // 1080x1920
  "narration": {
    "text": "Octopuses have three hearts. Two pump blood to the gills, and one pumps it to the rest of the body.",
    "preset": "calm_male"
  },
  "background": { "type": "gradient", "from_color": "#0f2027", "to_color": "#2c5364" },
  "tracks": [
    { "type": "text", "text": "Ocean facts", "position": "top" },
    { "type": "waveform", "position": "center" },
    { "type": "captions", "from_narration": true, "style": "single_word" },
    { "type": "progress" }
  ]
}
```

### Podcast / audiogram from the user's recording

```jsonc
{
  "audio": { "file": "episode.wav" },
  "music": { "file": "bed.mp3", "volume_percent": 15 },   // ducked under the voice, looped, faded
  "background": { "type": "image", "file": "cover.jpg", "darken": 0.5 },
  "tracks": [
    { "type": "chapter", "start_seconds": 0, "end_seconds": 5, "label_above_title": "Episode 12", "title": "Why sleep matters" },
    { "type": "waveform", "position": "center" },
    { "type": "captions", "words_file": "words.json" },     // from whisper, see below
    { "type": "progress" }
  ]
}
```

Word-exact captions for a recording:
`whisper-cli -m ggml-base.en.bin -f episode.wav -ml 1 -sow -oj -of words` writes `words.json`.
Without whisper, use `{"type": "captions", "text": "the transcript"}` (approximate timing).

### Explainer with timed cards over narration

Get word timings first so cards appear exactly when a word is spoken:

```bash
framex speak "First, the problem. Then, the fix." --preset warm_female --json -o /tmp/probe.wav
# {"ok":true,"words":[{"word":"First,","start_seconds":0.1,"end_seconds":0.4}, ...]}
```

Add `narration.silence_before_seconds` (default 0.3) to those times, then place tracks:

```jsonc
{
  "narration": { "text": "First, the problem. Then, the fix.", "preset": "warm_female" },
  "tracks": [
    { "type": "image", "file": "problem.jpg", "fill_frame": true, "zoom_end": 1.1, "end_seconds": 1.6 },
    { "type": "image", "file": "fix.jpg", "fill_frame": true, "zoom_end": 1.1, "start_seconds": 1.6 },
    { "type": "text", "text": "The problem", "position": "top", "animation": "pop", "end_seconds": 1.6 },
    { "type": "text", "text": "The fix", "position": "top", "animation": "pop", "start_seconds": 1.6 },
    { "type": "captions", "from_narration": true }
  ]
}
```

### Same timeline, other aspect ratios

```bash
framex render timeline.json -o wide.mp4   --size 1920x1080
framex render timeline.json -o short.mp4  --size 1080x1920
framex render timeline.json -o square.mp4 --size 1080x1080
```

### Voice-over audio only (no video)

```bash
framex speak "Welcome back to the show." --preset british_male -o intro.wav
ffmpeg -i intro.wav -b:a 192k intro.mp3        # if the user wants MP3
```

### Starter files

`framex new podcast|short|explainer -o timeline.json [--audio ep.wav] [--title "..."]`

## 5. Voices

Presets: `warm_female` (default), `bright_female`, `calm_male`, `deep_male`, `british_female`,
`british_male`, `fast_shorts`. `framex models` lists all 28 raw voices (`af_heart`,
`am_michael`, `bf_emma`, ...). Fine control goes in `narration.kokoro`:

```jsonc
"narration": {
  "text": "Dr. Patel spent $3.50 in 1987.",
  "preset": "calm_male",
  "kokoro": { "voice": [{"voice": "am_michael", "weight": 0.7}, {"voice": "am_fenrir", "weight": 0.3}], "speed": 1.1 },
  "pronunciations": { "Patel": "puh tell" }       // fix any word the warnings mention
}
```

English only for now. Numbers, money, dates and abbreviations are read naturally. Speech is
cached, so re-rendering after visual changes is fast.

## 6. Licence of the output

Videos and audio made with framex can be posted and monetised on YouTube, Instagram, TikTok,
etc. The built-in voice (Kokoro-82M) is Apache-2.0 and its output is free for commercial use.
Images, music and recordings the user supplies remain the user's responsibility.

## 7. Troubleshooting

| Symptom | Fix |
|---|---|
| `ffmpeg: not found` | Install ffmpeg (see step 1). |
| Warning: word not in dictionary | Add it to `narration.pronunciations`, or install `espeak-ng`. |
| A key is rejected | Check spelling with `framex schema`; the error lists accepted values. |
| Download failed | Check internet access, then rerun; partial files are retried. `FRAMEX_CACHE_DIR` moves the cache. |
| Text overflows | Lower `font_size_percent` or set `max_width_percent`. |
