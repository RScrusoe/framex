mod audio;
mod captions;
mod encode;
mod scene;
mod templates;
mod text;
mod timeline;
mod tts;

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::json;

use crate::encode::{AudioMix, Music, Voice};
use crate::scene::RenderSize;
use crate::templates::Template;
use crate::timeline::Loaded;
use crate::tts::kokoro::{Kokoro, ModelVariant, VOICES};

/// Render video from a declarative JSON timeline.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Render the timeline to an MP4.
    Render {
        timeline: PathBuf,
        #[arg(short, long, default_value = "out.mp4")]
        output: PathBuf,
        /// Half resolution, 15 fps, low bitrate — for fast iteration.
        #[arg(long)]
        preview: bool,
        /// Override output size, e.g. 1080x1920 for a vertical short from the same timeline.
        #[arg(long, value_parser = parse_size)]
        size: Option<(u32, u32)>,
        /// Print a machine-readable JSON summary on stdout.
        #[arg(long)]
        json: bool,
    },
    /// Render a single frame to PNG — the quickest way to check a layout.
    Still {
        timeline: PathBuf,
        /// Time in seconds.
        #[arg(long, default_value_t = 0.0)]
        at: f64,
        #[arg(short, long, default_value = "still.png")]
        output: PathBuf,
        #[arg(long, value_parser = parse_size)]
        size: Option<(u32, u32)>,
    },
    /// Check a timeline for errors without rendering. Never downloads or runs the voice model.
    Validate {
        timeline: PathBuf,
        /// Print a machine-readable JSON result on stdout (errors included).
        #[arg(long)]
        json: bool,
    },
    /// Speak text to a WAV file, to audition voices quickly. Same voice options as `narration`.
    Speak {
        text: String,
        #[arg(short, long, default_value = "speech.wav")]
        output: PathBuf,
        /// Voice style, e.g. warm_female, calm_male, british_female, fast_shorts.
        #[arg(long)]
        preset: Option<String>,
        /// Exact Kokoro voice, e.g. af_bella (overrides the preset). See `framex models`.
        #[arg(long)]
        voice: Option<String>,
        /// Speaking pace, 1.0 = natural.
        #[arg(long)]
        speed: Option<f32>,
        #[arg(long)]
        json: bool,
    },
    /// List voice models and voices, and whether they are downloaded. Use --download to prefetch.
    Models {
        /// Download ONNX Runtime, the model and the preset voices now instead of on first use.
        #[arg(long)]
        download: bool,
        /// With --download: fetch the 326 MB full-precision model instead of the 92 MB quantized one.
        #[arg(long)]
        full_precision: bool,
        /// With --download: fetch every voice, not only the ones presets use.
        #[arg(long)]
        all_voices: bool,
        #[arg(long)]
        json: bool,
    },
    /// Write a starter timeline from a template.
    New {
        template: Template,
        #[arg(short, long, default_value = "timeline.json")]
        output: PathBuf,
        /// Audio file to reference (relative to the timeline).
        #[arg(long)]
        audio: Option<String>,
        #[arg(long, default_value = "Episode title")]
        title: String,
    },
    /// Print the JSON Schema of a timeline, generated from the code (source of truth for every key).
    Schema,
    /// Print the guide: concepts, units and worked examples.
    Guide,
}

fn main() {
    let cli = Cli::parse();
    let wants_json = matches!(
        cli.command,
        Cmd::Validate { json: true, .. }
            | Cmd::Render { json: true, .. }
            | Cmd::Speak { json: true, .. }
            | Cmd::Models { json: true, .. }
    );
    if let Err(e) = run(cli) {
        if wants_json {
            println!("{}", json!({ "ok": false, "error": format!("{e:#}") }));
        } else {
            eprintln!("error: {e:#}");
        }
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Cmd::Render { timeline, output, preview, size, json } => {
            let mut loaded = timeline::load(&timeline)?;
            let mut render_size = render_size(&loaded.timeline.video, size);
            if preview {
                render_size = RenderSize {
                    width: even(render_size.width / 2),
                    height: even(render_size.height / 2),
                    fps: render_size.fps.min(15),
                };
            }
            let (mix, warnings) = prepare_audio(&mut loaded, Synthesis::IfNeeded)?;
            let scene = scene::build(&loaded, &render_size, voice_file(&mix))?;
            let report = encode::render_video(&scene, &mix, &output, encode::Quality { preview })?;
            if json {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "output": report.output,
                        "duration_seconds": report.duration_seconds,
                        "frames": report.frames,
                        "width_px": report.width,
                        "height_px": report.height,
                        "render_seconds": report.render_seconds,
                        "warnings": warnings,
                    })
                );
            }
            Ok(())
        }
        Cmd::Still { timeline, at, output, size } => {
            let mut loaded = timeline::load(&timeline)?;
            let (mix, _) = prepare_audio(&mut loaded, Synthesis::IfNeeded)?;
            let scene = scene::build(&loaded, &render_size(&loaded.timeline.video, size), voice_file(&mix))?;
            encode::write_still(&scene, at, &output)
        }
        Cmd::Validate { timeline, json } => {
            let mut loaded = timeline::load(&timeline)?;
            let (mix, warnings) = prepare_audio(&mut loaded, Synthesis::CacheOnly)?;
            let narration_pending = loaded.timeline.narration.is_some() && mix.voice.is_none();
            if narration_pending {
                let duration = loaded.timeline.video.duration_seconds.unwrap_or(f64::INFINITY);
                timeline::validate(&loaded, duration)?;
                let note = "narration is not generated yet; timings are checked against it on the first render";
                if json {
                    println!("{}", json!({ "ok": true, "narration_generated": false, "note": note }));
                } else {
                    println!("ok ({note})");
                }
                return Ok(());
            }
            let scene = scene::build(&loaded, &render_size(&loaded.timeline.video, None), voice_file(&mix))?;
            if json {
                println!(
                    "{}",
                    json!({
                        "ok": true,
                        "duration_seconds": scene.duration,
                        "frames": scene.frame_count(),
                        "width_px": scene.width,
                        "height_px": scene.height,
                        "warnings": warnings,
                    })
                );
            } else {
                println!("ok: {:.2}s, {} frames", scene.duration, scene.frame_count());
            }
            Ok(())
        }
        Cmd::Speak { text, output, preset, voice, speed, json } => {
            let mut narration = json!({ "text": text, "silence_before_seconds": 0, "silence_after_seconds": 0.2 });
            if let Some(preset) = preset {
                narration["preset"] = json!(preset);
            }
            if let Some(voice) = voice {
                narration["kokoro"]["voice"] = json!(voice);
            }
            if let Some(speed) = speed {
                narration["kokoro"]["speed"] = json!(speed);
            }
            let narration: timeline::Narration =
                serde_path_to_error::deserialize(narration).map_err(|e| anyhow::anyhow!("{}", e.into_inner()))?;
            let narrated = tts::narrate(&narration)?;
            std::fs::copy(&narrated.wav, &output).with_context(|| format!("writing {}", output.display()))?;
            print_warnings(&narrated.warnings);
            if json {
                println!("{}", json!({ "ok": true, "output": output, "from_cache": narrated.from_cache, "words": narrated.words.iter().map(|(word, start, end)| json!({ "word": word, "start_seconds": start, "end_seconds": end })).collect::<Vec<_>>(), "warnings": narrated.warnings }));
            } else {
                eprintln!("framex: wrote {}", output.display());
            }
            Ok(())
        }
        Cmd::Models { download, full_precision, all_voices, json } => {
            let kokoro = Kokoro::new(&tts::models_dir());
            if download {
                let variant = if full_precision { ModelVariant::Fp32 } else { ModelVariant::Quantized };
                tts::kokoro::runtime::library_path(&tts::models_dir())?;
                tts::kokoro::pronunciation_data::ensure(&tts::models_dir(), false)?;
                tts::kokoro::pronunciation_data::ensure(&tts::models_dir(), true)?;
                kokoro.model_path(variant)?;
                for (name, _) in VOICES.iter().filter(|(name, _)| all_voices || tts::PRESET_VOICES.contains(name)) {
                    kokoro.voice_path(name)?;
                }
            }
            print_models(&kokoro, json);
            Ok(())
        }
        Cmd::New { template, output, audio, title } => {
            if output.exists() {
                bail!("{} already exists", output.display());
            }
            let json = templates::render(template, audio.as_deref(), &title);
            write(&output, &json)?;
            eprintln!("framex: wrote {}", output.display());
            Ok(())
        }
        Cmd::Schema => {
            println!("{}", timeline::json_schema());
            Ok(())
        }
        Cmd::Guide => {
            print!("{}", include_str!("../SCHEMA.md"));
            Ok(())
        }
    }
}

#[derive(PartialEq)]
enum Synthesis {
    IfNeeded,
    CacheOnly,
}

/// Resolves the voice track (recorded `audio` or synthesised `narration`) and music.
/// Narration runs before rendering, never alongside it: both want every CPU core.
fn prepare_audio(loaded: &mut Loaded, synthesis: Synthesis) -> Result<(AudioMix, Vec<String>)> {
    let tl = &loaded.timeline;
    let mut warnings = Vec::new();
    let voice = if let Some(narration) = &tl.narration {
        let narrated = match synthesis {
            Synthesis::CacheOnly => tts::cached(narration),
            Synthesis::IfNeeded => {
                // Catch mistakes before a possibly long model download.
                timeline::validate(loaded, tl.video.duration_seconds.unwrap_or(f64::INFINITY))?;
                Some(tts::narrate(narration)?)
            }
        };
        narrated.map(|narrated| {
            print_warnings(&narrated.warnings);
            warnings = narrated.warnings;
            loaded.narration_words = narrated.words;
            Voice { file: narrated.wav, volume: narration.volume_percent / 100.0 }
        })
    } else {
        tl.audio.as_ref().map(|a| Voice { file: loaded.resolve(&a.file), volume: a.volume_percent / 100.0 })
    };
    let music = tl.music.as_ref().map(|m| Music {
        file: loaded.resolve(&m.file),
        volume: m.volume_percent / 100.0,
        duck_under_voice: m.duck_under_voice,
        loop_music: m.loop_music,
        fade_in_seconds: m.fade_in_seconds,
        fade_out_seconds: m.fade_out_seconds,
        skip_first_seconds: m.skip_first_seconds,
    });
    Ok((AudioMix { voice, music }, warnings))
}

fn print_warnings(warnings: &[String]) {
    for warning in warnings {
        eprintln!("framex: warning: {warning}");
    }
}

fn print_models(kokoro: &Kokoro, as_json: bool) {
    let runtime_downloaded = tts::kokoro::runtime::is_downloaded(&tts::models_dir());
    let pronunciation_downloaded = tts::kokoro::pronunciation_data::is_downloaded(&tts::models_dir());
    let models: Vec<_> = ModelVariant::ALL
        .iter()
        .map(|variant| {
            let file = kokoro.model_file(*variant);
            let name = match variant {
                ModelVariant::Quantized => "quantized",
                ModelVariant::Fp32 => "full_precision",
            };
            json!({ "engine": "kokoro", "model": name, "downloaded": file.is_file(), "path": file })
        })
        .collect();
    let voices: Vec<_> = VOICES
        .iter()
        .map(|(name, about)| json!({ "voice": name, "about": about, "downloaded": kokoro.voice_file(name).is_file() }))
        .collect();
    if as_json {
        println!(
            "{}",
            json!({ "ok": true, "cache_dir": tts::cache_root(), "onnx_runtime_downloaded": runtime_downloaded, "pronunciation_data_downloaded": pronunciation_downloaded, "models": models, "voices": voices })
        );
        return;
    }
    println!("cache: {}", tts::cache_root().display());
    let runtime_mark = if runtime_downloaded { "downloaded" } else { "downloads on first use" };
    println!("\nONNX Runtime (runs the voice model): {runtime_mark}");
    let pronunciation_mark = if pronunciation_downloaded { "downloaded" } else { "downloads on first use" };
    println!("pronunciation dictionaries (US + UK): {pronunciation_mark}");
    println!("\nkokoro models (set with narration.kokoro.model):");
    for m in &models {
        let mark = if m["downloaded"] == true { "downloaded" } else { "downloads on first use" };
        println!("  {:<15} {mark}", m["model"].as_str().unwrap_or_default());
    }
    println!("\nkokoro voices (set with narration.kokoro.voice):");
    for v in &voices {
        let mark = if v["downloaded"] == true { "  [downloaded]" } else { "" };
        println!("  {:<12} {}{mark}", v["voice"].as_str().unwrap_or_default(), v["about"].as_str().unwrap_or_default());
    }
}

fn render_size(video: &timeline::Video, size: Option<(u32, u32)>) -> RenderSize {
    let (width, height) = size.unwrap_or(video.size());
    RenderSize { width, height, fps: video.fps() }
}

fn voice_file(mix: &AudioMix) -> Option<&Path> {
    mix.voice.as_ref().map(|v| v.file.as_path())
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or("expected WIDTHxHEIGHT, e.g. 1080x1920")?;
    let parse = |v: &str| v.parse::<u32>().map_err(|e| format!("{v:?}: {e}"));
    let (w, h) = (parse(w)?, parse(h)?);
    if w % 2 == 1 || h % 2 == 1 {
        return Err("width and height must be even".into());
    }
    Ok((w, h))
}

fn even(v: u32) -> u32 {
    v & !1
}

fn write(path: &Path, content: &str) -> Result<()> {
    std::fs::write(path, content).with_context(|| format!("writing {}", path.display()))
}
