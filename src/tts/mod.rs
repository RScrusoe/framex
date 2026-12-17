//! Turns a timeline's `narration` into a WAV file plus word timings.
//!
//! Synthesis is cached by a hash of everything that affects the sound, so re-rendering a
//! timeline (or changing only its visuals) never re-runs the voice model.

pub mod kokoro;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::timeline::{KokoroAccent, KokoroModel, KokoroVoice, Narration, VoicePreset, Word};
use kokoro::{Accent, Kokoro, KokoroSettings, ModelVariant, VoiceChoice};

/// Voices used by `VoicePreset`s; `framex models --download` prefetches these.
pub const PRESET_VOICES: &[&str] = &["af_heart", "af_bella", "am_michael", "am_fenrir", "bf_emma", "bm_george"];

/// Bump when synthesis changes in a way that should invalidate cached narration.
const NARRATION_CACHE_VERSION: u32 = 3;

pub struct Narrated {
    pub wav: PathBuf,
    pub words: Vec<Word>,
    pub warnings: Vec<String>,
    pub from_cache: bool,
}

#[derive(Serialize, Deserialize)]
struct CachedTimings {
    words: Vec<Word>,
    warnings: Vec<String>,
}

/// `$FRAMEX_CACHE_DIR`, else `~/.cache/framex`.
pub fn cache_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("FRAMEX_CACHE_DIR") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join(".cache").join("framex")
}

pub fn models_dir() -> PathBuf {
    cache_root().join("models")
}

/// Narration audio and timings from the cache, without running or downloading anything.
pub fn cached(narration: &Narration) -> Option<Narrated> {
    let (wav, timings) = cache_paths(narration, &settings_for(narration));
    let cached: CachedTimings = serde_json::from_str(&std::fs::read_to_string(&timings).ok()?).ok()?;
    wav.is_file().then_some(Narrated { wav, words: cached.words, warnings: cached.warnings, from_cache: true })
}

/// Narration audio and timings, synthesising (and downloading the model) only on a cache miss.
pub fn narrate(narration: &Narration) -> Result<Narrated> {
    if let Some(hit) = cached(narration) {
        return Ok(hit);
    }
    let settings = settings_for(narration);
    let (wav, timings) = cache_paths(narration, &settings);
    let started = std::time::Instant::now();
    let speech = Kokoro::new(&models_dir()).synthesize(&narration.text, &settings)?;

    let lead_samples = (narration.silence_before_seconds.max(0.0) * speech.sample_rate as f64) as usize;
    let tail_samples = (narration.silence_after_seconds.max(0.0) * speech.sample_rate as f64) as usize;
    let lead_seconds = lead_samples as f64 / speech.sample_rate as f64;
    let words: Vec<Word> = speech
        .words
        .iter()
        .map(|w| (w.text.clone(), round_ms(w.start_seconds + lead_seconds), round_ms(w.end_seconds + lead_seconds)))
        .collect();

    let dir = wav.parent().context("narration cache path has a parent")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    write_wav(&wav, speech.sample_rate, lead_samples, &speech.samples, tail_samples)?;
    let cached = CachedTimings { words, warnings: speech.warnings };
    std::fs::write(&timings, serde_json::to_string(&cached)?)
        .with_context(|| format!("writing {}", timings.display()))?;

    let spoken = speech.samples.len() as f64 / speech.sample_rate as f64;
    eprintln!("framex: narrated {spoken:.1}s of speech in {:.1}s", started.elapsed().as_secs_f64());
    Ok(Narrated { wav, words: cached.words, warnings: cached.warnings, from_cache: false })
}

/// The preset's settings with every key from the raw `kokoro` block applied on top.
fn settings_for(narration: &Narration) -> KokoroSettings {
    let (preset_voice, preset_speed, preset_pause) = preset_values(narration.preset);
    let raw = &narration.kokoro;
    let voice = match &raw.voice {
        None => VoiceChoice::Single(preset_voice.to_string()),
        Some(KokoroVoice::Name(name)) => VoiceChoice::Single(name.0.clone()),
        Some(KokoroVoice::Blend(parts)) => {
            VoiceChoice::Blend(parts.iter().map(|p| (p.voice.0.clone(), p.weight)).collect())
        }
    };
    let accent = match raw.accent {
        Some(KokoroAccent::American) => Accent::American,
        Some(KokoroAccent::British) => Accent::British,
        None if lead_voice(&voice).starts_with('b') => Accent::British,
        None => Accent::American,
    };
    KokoroSettings {
        voice,
        speed: raw.speed.unwrap_or(preset_speed),
        model_variant: match raw.model.unwrap_or_default() {
            KokoroModel::Quantized => ModelVariant::Quantized,
            KokoroModel::FullPrecision => ModelVariant::Fp32,
        },
        pause_between_sentences_seconds: raw.pause_between_sentences_seconds.unwrap_or(preset_pause),
        pronunciations: narration.pronunciations.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        accent,
        use_espeak_if_available: raw.use_espeak_if_available.unwrap_or(true),
        threads: raw.threads,
    }
}

/// (voice, speed, pause between sentences in seconds).
fn preset_values(preset: VoicePreset) -> (&'static str, f32, f32) {
    match preset {
        VoicePreset::WarmFemale => ("af_heart", 1.0, 0.25),
        VoicePreset::BrightFemale => ("af_bella", 1.05, 0.22),
        VoicePreset::CalmMale => ("am_michael", 0.95, 0.35),
        VoicePreset::DeepMale => ("am_fenrir", 1.0, 0.3),
        VoicePreset::BritishFemale => ("bf_emma", 1.0, 0.3),
        VoicePreset::BritishMale => ("bm_george", 0.95, 0.3),
        VoicePreset::FastShorts => ("af_heart", 1.15, 0.12),
    }
}

fn lead_voice(voice: &VoiceChoice) -> &str {
    match voice {
        VoiceChoice::Single(name) => name,
        VoiceChoice::Blend(parts) => parts.first().map_or("", |(name, _)| name),
    }
}

/// Threads are left out of the key: they change speed, not sound.
fn cache_paths(narration: &Narration, settings: &KokoroSettings) -> (PathBuf, PathBuf) {
    let mut pronunciations: Vec<_> = settings.pronunciations.iter().collect();
    pronunciations.sort();
    let key = format!(
        "{NARRATION_CACHE_VERSION}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        env!("CARGO_PKG_VERSION"),
        settings.voice,
        settings.speed,
        settings.model_variant.file_name(),
        settings.pause_between_sentences_seconds,
        settings.accent == Accent::British,
        pronunciations,
        settings.use_espeak_if_available,
        narration.silence_before_seconds,
        narration.silence_after_seconds,
        narration.text,
    );
    let dir = cache_root().join("narration");
    let name = format!("{:016x}", fnv1a(key.as_bytes()));
    (dir.join(format!("{name}.wav")), dir.join(format!("{name}.json")))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, b| (hash ^ *b as u64).wrapping_mul(0x100000001b3))
}

fn write_wav(path: &Path, sample_rate: u32, lead: usize, samples: &[f32], tail: usize) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let partial = path.with_extension("wav.part");
    let mut writer = hound::WavWriter::create(&partial, spec).with_context(|| format!("creating {}", partial.display()))?;
    let silence = std::iter::repeat_n(0.0f32, lead);
    for sample in silence.chain(samples.iter().copied()).chain(std::iter::repeat_n(0.0, tail)) {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    std::fs::rename(&partial, path).with_context(|| format!("moving {} into place", path.display()))
}

fn round_ms(seconds: f64) -> f64 {
    (seconds * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn narration(json: &str) -> Narration {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn every_preset_uses_a_known_prefetched_voice() {
        use VoicePreset::*;
        for preset in [WarmFemale, BrightFemale, CalmMale, DeepMale, BritishFemale, BritishMale, FastShorts] {
            let (voice, _, _) = preset_values(preset);
            assert!(kokoro::VOICES.iter().any(|(name, _)| *name == voice), "{voice} not in VOICES");
            assert!(PRESET_VOICES.contains(&voice), "{voice} not in PRESET_VOICES");
        }
    }

    #[test]
    fn raw_kokoro_settings_win_over_the_preset() {
        let n = narration(r#"{ "text": "hi", "preset": "calm_male", "kokoro": { "voice": "bf_emma", "speed": 1.3 } }"#);
        let settings = settings_for(&n);
        assert!(matches!(&settings.voice, VoiceChoice::Single(v) if v == "bf_emma"));
        assert_eq!(settings.speed, 1.3);
        assert_eq!(settings.pause_between_sentences_seconds, 0.35);
        assert!(settings.accent == Accent::British);
    }

    #[test]
    fn unknown_voice_is_rejected_with_the_list_of_voices() {
        let error = serde_json::from_str::<Narration>(r#"{ "text": "hi", "kokoro": { "voice": "af_nope" } }"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("af_heart"), "{error}");
        let blend_error = serde_json::from_str::<Narration>(
            r#"{ "text": "hi", "kokoro": { "voice": [{ "voice": "af_nope", "weight": 1 }] } }"#,
        )
        .unwrap_err()
        .to_string();
        assert!(blend_error.contains("af_heart"), "{blend_error}");
    }

    #[test]
    fn cache_key_ignores_threads_but_not_text() {
        let a = narration(r#"{ "text": "hi" }"#);
        let b = narration(r#"{ "text": "hi", "kokoro": { "threads": 4 } }"#);
        let c = narration(r#"{ "text": "hello" }"#);
        let key = |n: &Narration| cache_paths(n, &settings_for(n)).0;
        assert_eq!(key(&a), key(&b));
        assert_ne!(key(&a), key(&c));
    }
}
