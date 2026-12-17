# framex goals

Read this before changing framex. It records what the project is for and the
rules every change must respect. README.md is for users; this file is for the
AI sessions (and humans) who build framex.

## What framex is

A single Rust binary that turns a declarative JSON timeline into a finished
MP4 ("video as data"). An AI agent writes the JSON, framex renders it. Typical
outputs: podcast/audiogram videos, explainers, YouTube and Instagram shorts.

## Who uses it

**AI agents are the primary users.** A human rarely runs a command or writes
JSON by hand. Every design choice is judged by: can an agent compose a large,
correct timeline on its first try, and fix it from the error message alone?

## Core philosophy

1. **Tiny JSON for simple videos.** A useful video must need only a few keys.
   Every option has a high-quality default, so omitting it still looks good.
2. **Everything customisable for power users.** Expose as many parameters as
   we can build. Simple and powerful coexist through layering:
   - a named choice (`"position": "bottom"`, `"preset": "warm_narrator"`) for
     the common case, and
   - raw values (`"position": {"x_percent": 12, "y_percent": 80}`, a raw
     engine block) for full control. Raw values win over the named choice.
3. **Performance and latency come first.** Prepare everything once up front
   (rasterise text, pre-draw cards, analyse audio), render frames in parallel,
   stream to ffmpeg. Measure render speed before and after a change; never
   regress it without a clear reason. Cache expensive results (e.g. TTS audio
   keyed by engine + voice + text + settings).
4. **Self-explanatory keys, no cryptic names.** No `x`, `a`, `b`, `sz`. A key
   says what it is and, where relevant, its unit: `start_seconds`,
   `font_size_percent`, `width_percent`, `fade_seconds`. Enum values are words
   (`"top"`, `"center"`, `"bottom"`), never magic numbers or numeric ids.
5. **Strict and helpful validation.** Unknown keys are errors (catches typos).
   Errors name the exact JSON path, what was expected, and how to fix it.
   Report every problem at once, not just the first.
6. **Self-describing tool.** `framex schema` prints the full JSON Schema,
   generated from the Rust types and their doc comments, so the docs can never
   drift from the code. Commands offer `--json` output for agents.
7. **Grow in layers.** Keep the product working end to end. Add capability on
   top of something that already renders; never leave it half-broken.

## Hard rules

- **No Python, ever.** All ML runs in Rust (ONNX via `ort`). An external
  binary is acceptable only as an optional subprocess (e.g. ffmpeg, espeak-ng).
- **Nothing is downloaded at install.** Models (e.g. Kokoro TTS) download on
  the first render of a timeline that uses them, to `~/.cache/framex/models`,
  with progress shown on stderr. `framex models` lists and prefetches them.
- **Licences must allow commercial use of the output.** framex is open source
  and free (no commercialisation), but its users post videos to YouTube and
  Instagram commercially. Only ship or download models and assets whose
  licence allows that (Apache-2.0, MIT, OFL, CC0, CC-BY with attribution).
  Never link GPL code into the binary; call GPL tools only as optional
  subprocesses. Rejected: F5-TTS and XTTS-v2 (non-commercial).
- **JSON is the format.** JSONC-style `//` and `/* */` comments are accepted
  so example timelines can explain themselves. TOML may come later.

## Units (one timeline renders at any aspect ratio)

- Positions and widths: percent of the frame width or height (0 to 100).
- Sizes (font size, bar height): percent of the frame's shorter side.
- Times: seconds.
- Colors: `#rrggbb` or `#rrggbbaa`.

## Where things live

- `src/timeline.rs`: the schema (serde + schemars types), loading, validation.
- `src/scene.rs`: turns a timeline into prepared layers and draws frames.
- `src/encode.rs`: parallel frame rendering piped to ffmpeg.
- `src/tts/`: text-to-speech engines (Kokoro) and model downloads.
- `src/captions.rs`: word timings, line grouping, karaoke.
- `SCHEMA.md`: the human guide with examples. `framex schema` is the source of truth.
- `vendor/misaki-rs`: misaki-rs patched to read its dictionaries from the model cache
  (downloaded on first narration) instead of embedding ~19 MB in the binary. Keep the
  binary small: never embed large data; download it on first use instead.
