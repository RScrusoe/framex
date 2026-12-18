# framex

> **Paste this into Claude, Codex, Gemini or any other AI agent:**
>
> `Read https://raw.githubusercontent.com/RScrusoe/framex/main/AGENT_GUIDE.md, install framex, then make me a 30-second narrated YouTube Short about octopuses.`

**The engine for faceless YouTube and Instagram channels.** Script → AI voice → captions →
MP4, in seconds, on your own machine. No subscriptions, no watermark, free for commercial use.

You describe a video in a few lines of JSON (or let your AI write them) and framex renders
it: a built-in AI voice (or your recording), karaoke captions, audio-reactive waveform,
chapter cards, text, images, background music with ducking, and a progress bar. One
timeline renders at 16:9, 9:16 and 1:1.

AI-first: the JSON is tiny for simple videos, every parameter is exposed for full control,
keys say what they mean (`start_seconds`, `font_size_percent`), and errors name the exact
key and how to fix it. Good for Shorts and Reels, podcast clips and explainers.

- **Agents start here:** [AGENT_GUIDE.md](AGENT_GUIDE.md) (install, workflow, recipes, voices).
- **Every key:** [SCHEMA.md](SCHEMA.md), also printed by `framex guide`; `framex schema` prints the JSON Schema.

## Install

```bash
curl -fsSL https://raw.githubusercontent.com/RScrusoe/framex/main/install.sh | sh
```

Prebuilt for macOS (Apple Silicon, Intel) and Linux (x86_64, arm64); Windows zips are on the
[releases page](https://github.com/RScrusoe/framex/releases/latest). Needs `ffmpeg` on PATH.
From source: `cargo install --git https://github.com/RScrusoe/framex`.

The binary is ~8 MB. The voice model and its runtime (~120 MB) download once, on the first
narration, to `~/.cache/framex` (`FRAMEX_CACHE_DIR` overrides); `framex models --download`
fetches them up front.

## Example

```jsonc
{
  "video": { "preset": "portrait" },
  "narration": { "text": "Octopuses have three hearts.", "preset": "calm_male" },
  "tracks": [
    { "type": "text", "text": "Ocean facts", "position": "top" },
    { "type": "waveform" },
    { "type": "captions", "from_narration": true }   // word timings come from the voice
  ]
}
```

```bash
framex validate timeline.json --json          # every problem at once, with JSON paths
framex still timeline.json --at 2 -o f.png    # check one frame
framex render timeline.json -o short.mp4      # ~5x realtime at 1080x1920 on an M-series Mac
framex speak "Hello there." -o hi.wav         # voice-over audio only
```

More in [examples/](examples).

## Can I post the videos commercially?

Yes. What you make with framex is yours to post and monetise on YouTube, Instagram, TikTok
and anywhere else. The built-in voice is [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M)
(Apache-2.0), whose output is free for commercial use. Images, music and recordings you add
are your responsibility.

## How it works

1. Parse and validate the timeline (unknown keys rejected, all problems reported at once).
2. Narration: misaki (grapheme to phoneme) then Kokoro through ONNX Runtime, all in Rust with
   no Python. Speech is cached by text, voice and settings.
3. Prepare once: audio spectrum per frame, text shaped with `cosmic-text`, cards drawn with
   `tiny-skia`.
4. Render frames in parallel (`rayon`) and stream them to ffmpeg, which mixes the audio and encodes.

| Path | Role |
|---|---|
| `src/timeline.rs` | Schema types, defaults, validation |
| `src/scene.rs` | Prepares layers and draws a frame |
| `src/captions.rs` | Word sources and line grouping |
| `src/text.rs` | Text shaping to pixmaps |
| `src/audio.rs` | Audio decode and spectrum bars |
| `src/encode.rs` | Parallel render, ffmpeg pipe, PNG stills |
| `src/tts/` | Narration cache and the Kokoro engine (phonemes, inference, downloads) |
| `src/templates.rs` | `framex new` starters |
| `vendor/misaki-rs` | misaki-rs 0.12 (MIT), patched to load its dictionaries from the cache |

Contributors and AI sessions changing framex: read [GOALS.md](GOALS.md) first.

## Roadmap

- `framex transcribe` (built-in whisper) for word-exact captions of recordings.
- More voices and languages behind the same `narration` block.
- Video b-roll clips, segment caching, keyframe animation.

## Licence

framex is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your
option. Licences of the compiled-in crates: [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
