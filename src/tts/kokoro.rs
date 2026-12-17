//! Kokoro-82M text-to-speech (Apache-2.0 weights) running on ONNX Runtime.
//!
//! Model, voices and G2P data never touch Python. The ONNX model and voice
//! files download lazily into `cache_dir` on first use; the phoneme vocabulary
//! and misaki's English lexicons are compiled into the binary.

mod download;
mod phonemize;
pub mod pronunciation_data;
pub mod runtime;
mod vocab;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, anyhow, bail, ensure};
use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::{AutoDevicePolicy, GraphOptimizationLevel};
use ort::value::Tensor;
use serde::Serialize;

use phonemize::{Boundary, OovReport, PhonemizedWord, Phonemizer};

pub const SAMPLE_RATE: u32 = 24_000;

const REPOSITORY_URL: &str =
    "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX-timestamped/resolve/main";
const MODEL_DIRECTORY: &str = "kokoro-82m-v1.0-timestamped";
const STYLE_WIDTH: usize = 256;
/// The model's context is 512 ids including the two pad ids.
const MAX_PHONEME_TOKENS: usize = 510;
/// Samples per acoustic frame. Verified: the sum over tokens of
/// `max(1, round(duration))` times this equals the waveform length exactly.
const SAMPLES_PER_DURATION_UNIT: usize = 600;
const SPACE_ID: i64 = 16;

#[derive(Debug, Clone, PartialEq)]
pub enum VoiceChoice {
    Single(String),
    /// Weighted average of style vectors, e.g. `[("af_heart", 0.7), ("af_bella", 0.3)]`.
    /// Weights are normalised, so they need not sum to 1.
    Blend(Vec<(String, f32)>),
}

/// Only the two variants worth offering: in benchmarks the other exports were no faster
/// than `Quantized` and larger, with no quality gain over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelVariant {
    /// `model_quantized.onnx`, 92 MB, dynamic int8. ~1.5x faster than Fp32.
    Quantized,
    /// `model.onnx`, 326 MB, reference quality.
    Fp32,
}

impl ModelVariant {
    pub const ALL: [ModelVariant; 2] = [ModelVariant::Quantized, ModelVariant::Fp32];

    pub fn file_name(self) -> &'static str {
        match self {
            ModelVariant::Quantized => "model_quantized.onnx",
            ModelVariant::Fp32 => "model.onnx",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Accent {
    American,
    British,
}

#[derive(Debug, Clone)]
pub struct KokoroSettings {
    pub voice: VoiceChoice,
    /// 1.0 is natural pace; the model accepts roughly 0.5 to 2.0.
    pub speed: f32,
    pub model_variant: ModelVariant,
    pub pause_between_sentences_seconds: f32,
    /// Word -> `/phonemes/` (misaki symbols, slash-wrapped) or a plain-text respelling.
    pub pronunciations: HashMap<String, String>,
    pub accent: Accent,
    /// Pronounce out-of-dictionary words with an `espeak-ng` subprocess when it is on PATH.
    pub use_espeak_if_available: bool,
    /// ONNX Runtime intra-op threads; `None` lets ONNX Runtime pick (all cores).
    pub threads: Option<usize>,
}

impl Default for KokoroSettings {
    fn default() -> Self {
        Self {
            voice: VoiceChoice::Single("af_heart".to_string()),
            speed: 1.0,
            model_variant: ModelVariant::Quantized,
            pause_between_sentences_seconds: 0.25,
            pronunciations: HashMap::new(),
            accent: Accent::American,
            use_espeak_if_available: true,
            threads: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SpokenWord {
    /// The word as written, with trailing punctuation attached.
    pub text: String,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

#[derive(Debug, Clone)]
pub struct Speech {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
    pub words: Vec<SpokenWord>,
    /// Words that were not in the dictionary, and how each was handled.
    pub warnings: Vec<String>,
}

/// Loaded Kokoro state. Loading the model (~0.3-1 s) and misaki's lexicons
/// (~0.2 s) dominates short syntheses, so framex should hold one of these.
pub struct Kokoro {
    cache_dir: PathBuf,
    sessions: HashMap<SessionKey, Session>,
    phonemizers: HashMap<(Accent, bool), Phonemizer>,
    voices: HashMap<String, Arc<Vec<f32>>>,
}

impl Kokoro {
    pub fn new(cache_dir: &Path) -> Self {
        Self {
            cache_dir: cache_dir.to_path_buf(),
            sessions: HashMap::new(),
            phonemizers: HashMap::new(),
            voices: HashMap::new(),
        }
    }

    pub fn synthesize(&mut self, text: &str, settings: &KokoroSettings) -> Result<Speech> {
        ensure!(
            settings.speed.is_finite() && settings.speed > 0.0,
            "speed must be a positive number, got {}",
            settings.speed
        );
        let style_table = self.style_table(&settings.voice)?;

        let mut report = OovReport::default();
        let british = settings.accent == Accent::British;
        let phonemizer_key = (settings.accent, settings.use_espeak_if_available);
        if !self.phonemizers.contains_key(&phonemizer_key) {
            pronunciation_data::ensure(&self.cache_dir, british)?;
            self.phonemizers.insert(
                phonemizer_key,
                Phonemizer::new(british, settings.use_espeak_if_available),
            );
        }
        let phonemizer = &self.phonemizers[&phonemizer_key];
        let words = phonemizer.phonemize(text, &settings.pronunciations, &mut report)?;
        let chunks = split_into_chunks(&words)?;

        let session = self.session(SessionKey {
            variant: settings.model_variant,
            threads: settings.threads,
        })?;
        let pause_samples =
            (settings.pause_between_sentences_seconds.max(0.0) * SAMPLE_RATE as f32) as usize;
        let mut samples: Vec<f32> = Vec::new();
        let mut spoken_words: Vec<SpokenWord> = Vec::new();
        for (index, chunk) in chunks.iter().enumerate() {
            if index > 0 {
                samples.resize(samples.len() + pause_samples, 0.0);
            }
            let rendered = run_model(session, chunk, &style_table, settings.speed)?;
            let voiced = trim_to_voice(&rendered.samples);
            let offset_seconds =
                (samples.len() as f64 - voiced.start as f64) / SAMPLE_RATE as f64;
            spoken_words.extend(rendered.words.into_iter().map(|word| SpokenWord {
                start_seconds: (word.start_seconds + offset_seconds).max(0.0),
                end_seconds: word.end_seconds + offset_seconds,
                ..word
            }));
            samples.extend_from_slice(&rendered.samples[voiced]);
        }

        Ok(Speech {
            sample_rate: SAMPLE_RATE,
            samples,
            words: spoken_words,
            warnings: describe_oov(&report),
        })
    }

    fn session(&mut self, key: SessionKey) -> Result<&mut Session> {
        if !self.sessions.contains_key(&key) {
            let path = self.model_path(key.variant)?;
            let mut builder = Session::builder(ort_environment(&self.cache_dir)?)
                .map_err(ort_error)?
                .with_optimization_level(GraphOptimizationLevel::All)
                .map_err(ort_error)?
                // ort defaults to MaxEfficiency, which silently registers CoreML on macOS and
                // intermittently fails with "Failed to create MLModel"; CPU must mean CPU.
                .with_auto_device(AutoDevicePolicy::PreferCPU)
                .map_err(ort_error)?;
            if let Some(threads) = key.threads {
                builder = builder.with_intra_threads(threads).map_err(ort_error)?;
            }
            let session = builder
                .commit_from_file(&path)
                .map_err(ort_error)
                .with_context(|| format!("loading Kokoro model {}", path.display()))?;
            self.sessions.insert(key, session);
        }
        Ok(self.sessions.get_mut(&key).expect("session inserted above"))
    }


    /// Where a model variant lives once downloaded.
    pub fn model_file(&self, variant: ModelVariant) -> PathBuf {
        self.cache_dir.join(MODEL_DIRECTORY).join("onnx").join(variant.file_name())
    }

    /// Where a voice lives once downloaded.
    pub fn voice_file(&self, name: &str) -> PathBuf {
        self.cache_dir.join(MODEL_DIRECTORY).join("voices").join(format!("{name}.bin"))
    }

    /// The model file, downloaded first if missing.
    pub fn model_path(&self, variant: ModelVariant) -> Result<PathBuf> {
        let file_name = variant.file_name();
        download::ensure_file(
            &format!("{REPOSITORY_URL}/onnx/{file_name}"),
            &self.model_file(variant),
            &format!("Kokoro model {file_name}"),
        )
    }

    /// The voice file, downloaded first if missing.
    pub fn voice_path(&self, name: &str) -> Result<PathBuf> {
        download::ensure_file(
            &format!("{REPOSITORY_URL}/voices/{name}.bin"),
            &self.voice_file(name),
            &format!("Kokoro voice {name}"),
        )
    }

    /// The blended `[rows, 256]` style table, row `n` being the style for `n` tokens.
    fn style_table(&mut self, choice: &VoiceChoice) -> Result<Vec<f32>> {
        let weighted: Vec<(String, f32)> = match choice {
            VoiceChoice::Single(name) => vec![(name.clone(), 1.0)],
            VoiceChoice::Blend(parts) => parts.clone(),
        };
        ensure!(!weighted.is_empty(), "voice blend needs at least one voice");
        let total_weight: f32 = weighted.iter().map(|(_, weight)| *weight).sum();
        ensure!(
            weighted.iter().all(|(_, weight)| *weight >= 0.0) && total_weight > 0.0,
            "voice blend weights must be non-negative and not all zero"
        );

        let mut blended: Vec<f32> = Vec::new();
        for (name, weight) in &weighted {
            let voice = self.voice(name)?;
            if blended.is_empty() {
                blended = vec![0.0; voice.len()];
            }
            ensure!(
                blended.len() == voice.len(),
                "voice {name} has an unexpected size"
            );
            let share = weight / total_weight;
            for (accumulated, value) in blended.iter_mut().zip(voice.iter()) {
                *accumulated += value * share;
            }
        }
        Ok(blended)
    }

    fn voice(&mut self, name: &str) -> Result<Arc<Vec<f32>>> {
        if let Some(voice) = self.voices.get(name) {
            return Ok(voice.clone());
        }
        ensure!(
            VOICES.iter().any(|(voice, _)| *voice == name),
            "unknown Kokoro voice {name:?}; available: {}",
            VOICES
                .iter()
                .map(|(voice, _)| *voice)
                .collect::<Vec<_>>()
                .join(", ")
        );
        let path = self.voice_path(name)?;
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            bytes.len() % (4 * STYLE_WIDTH) == 0 && !bytes.is_empty(),
            "voice file {} is corrupt; delete it to re-download",
            path.display()
        );
        let values: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|quad| f32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]]))
            .collect();
        let voice = Arc::new(values);
        self.voices.insert(name.to_string(), voice.clone());
        Ok(voice)
    }
}

/// Kokoro v1.0 voices: name and description. `a`/`b` = American/British English,
/// then `f`/`m` = female/male. Non-English voices need a non-English G2P.
pub const VOICES: &[(&str, &str)] = &[
    (
        "af_heart",
        "American English, female (default, highest rated)",
    ),
    ("af_alloy", "American English, female"),
    ("af_aoede", "American English, female"),
    ("af_bella", "American English, female"),
    ("af_jessica", "American English, female"),
    ("af_kore", "American English, female"),
    ("af_nicole", "American English, female"),
    ("af_nova", "American English, female"),
    ("af_river", "American English, female"),
    ("af_sarah", "American English, female"),
    ("af_sky", "American English, female"),
    ("am_adam", "American English, male"),
    ("am_echo", "American English, male"),
    ("am_eric", "American English, male"),
    ("am_fenrir", "American English, male"),
    ("am_liam", "American English, male"),
    ("am_michael", "American English, male"),
    ("am_onyx", "American English, male"),
    ("am_puck", "American English, male"),
    ("am_santa", "American English, male"),
    ("bf_alice", "British English, female"),
    ("bf_emma", "British English, female"),
    ("bf_isabella", "British English, female"),
    ("bf_lily", "British English, female"),
    ("bm_daniel", "British English, male"),
    ("bm_fable", "British English, male"),
    ("bm_george", "British English, male"),
    ("bm_lewis", "British English, male"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SessionKey {
    variant: ModelVariant,
    threads: Option<usize>,
}

/// Phoneme ids for up to [`MAX_PHONEME_TOKENS`], with the token range each
/// word is audible for (its punctuation, and the pause it causes, excluded).
struct Chunk {
    ids: Vec<i64>,
    words: Vec<(String, std::ops::Range<usize>)>,
}

struct RenderedChunk {
    samples: Vec<f32>,
    words: Vec<SpokenWord>,
}

/// One chunk per sentence; a sentence over the token limit is split at its
/// last clause boundary (`, ; : —`) that fits, else at the last word that fits.
fn split_into_chunks(words: &[PhonemizedWord]) -> Result<Vec<Chunk>> {
    let tokenized: Vec<(&PhonemizedWord, Vec<i64>)> = words
        .iter()
        .map(|word| {
            (
                word,
                word.phonemes.chars().filter_map(vocab::token_id).collect(),
            )
        })
        .filter(|(_, ids): &(&PhonemizedWord, Vec<i64>)| !ids.is_empty())
        .collect();

    let mut chunks = Vec::new();
    let mut start = 0;
    while start < tokenized.len() {
        let mut token_count = 0;
        let mut end = start;
        let mut last_clause_end = None;
        let mut hit_token_limit = false;
        while end < tokenized.len() {
            let separator = usize::from(end > start);
            let next_count = token_count + separator + tokenized[end].1.len();
            if next_count > MAX_PHONEME_TOKENS {
                hit_token_limit = true;
                break;
            }
            token_count = next_count;
            end += 1;
            match tokenized[end - 1].0.boundary {
                Boundary::Sentence => break,
                Boundary::Clause => last_clause_end = Some(end),
                Boundary::None => {}
            }
        }
        if end == start {
            bail!(
                "the word {:?} is longer than Kokoro's {MAX_PHONEME_TOKENS}-phoneme limit",
                tokenized[start].0.text
            );
        }
        if hit_token_limit && let Some(clause_end) = last_clause_end {
            end = clause_end;
        }
        chunks.push(build_chunk(&tokenized[start..end]));
        start = end;
    }
    Ok(chunks)
}

fn build_chunk(words: &[(&PhonemizedWord, Vec<i64>)]) -> Chunk {
    let mut ids = Vec::new();
    let mut ranges = Vec::new();
    for (index, (word, word_ids)) in words.iter().enumerate() {
        if index > 0 {
            ids.push(SPACE_ID);
        }
        let start = ids.len();
        ids.extend_from_slice(word_ids);
        let spoken = word_ids
            .iter()
            .position(|id| !vocab::is_punctuation(*id))
            .unwrap_or(0)
            ..word_ids
                .iter()
                .rposition(|id| !vocab::is_punctuation(*id))
                .map_or(word_ids.len(), |last| last + 1);
        ranges.push((word.text.clone(), start + spoken.start..start + spoken.end));
    }
    Chunk { ids, words: ranges }
}

fn run_model(
    session: &mut Session,
    chunk: &Chunk,
    style_table: &[f32],
    speed: f32,
) -> Result<RenderedChunk> {
    let rows = style_table.len() / STYLE_WIDTH;
    let style_row = chunk.ids.len().min(rows - 1);
    let style = style_table[style_row * STYLE_WIDTH..(style_row + 1) * STYLE_WIDTH].to_vec();

    let mut input_ids = Vec::with_capacity(chunk.ids.len() + 2);
    input_ids.push(vocab::PAD_ID);
    input_ids.extend_from_slice(&chunk.ids);
    input_ids.push(vocab::PAD_ID);
    let length = input_ids.len();

    let outputs = session
        .run(ort::inputs![
            "input_ids" => Tensor::from_array(([1usize, length], input_ids)).map_err(ort_error)?,
            "style" => Tensor::from_array(([1usize, STYLE_WIDTH], style)).map_err(ort_error)?,
            "speed" => Tensor::from_array(([1usize], vec![speed])).map_err(ort_error)?,
        ])
        .map_err(ort_error)?;
    let (_, waveform) = outputs["waveform"]
        .try_extract_tensor::<f32>()
        .map_err(ort_error)?;
    let (_, durations) = outputs["durations"]
        .try_extract_tensor::<f32>()
        .map_err(ort_error)?;
    ensure!(
        durations.len() == length,
        "model returned {} durations for {length} tokens",
        durations.len()
    );

    // Cumulative start of every token in samples; index 0 is the leading pad.
    let mut token_starts = Vec::with_capacity(length + 1);
    let mut cursor = 0.0f64;
    for duration in durations {
        token_starts.push(cursor);
        cursor += frames_for(*duration) as f64 * SAMPLES_PER_DURATION_UNIT as f64;
    }
    token_starts.push(cursor);
    if std::env::var_os("KOKORO_DEBUG_DURATIONS").is_some() {
        eprintln!(
            "raw durations sum {}, rounded frames x {SAMPLES_PER_DURATION_UNIT} = {cursor} samples; waveform {} samples",
            durations.iter().sum::<f32>(),
            waveform.len()
        );
    }
    // Guards against a one-frame disagreement in half-precision variants,
    // where a duration near x.5 can round differently inside the graph.
    let scale = if cursor > 0.0 {
        waveform.len() as f64 / cursor
    } else {
        1.0
    };
    let seconds = |sample: f64| sample * scale / SAMPLE_RATE as f64;
    let voiced = VoicedFrames::measure(waveform);

    let words = chunk
        .words
        .iter()
        .map(|(text, range)| {
            let start = token_starts[range.start + 1] * scale;
            let end = token_starts[range.end + 1] * scale;
            SpokenWord {
                text: text.clone(),
                start_seconds: seconds(start / scale),
                end_seconds: seconds(voiced.trim_trailing_silence(start, end) / scale),
            }
        })
        .collect();
    Ok(RenderedChunk {
        samples: waveform.to_vec(),
        words,
    })
}

/// The model rounds each predicted duration to whole frames (minimum 1)
/// before upsampling, but exports the unrounded value.
fn frames_for(duration: f32) -> u32 {
    duration.round().max(1.0) as u32
}

fn describe_oov(report: &OovReport) -> Vec<String> {
    let mut warnings = Vec::new();
    if !report.espeak.is_empty() {
        warnings.push(format!(
            "not in the dictionary, pronounced with espeak-ng: {}",
            report.espeak.join(", ")
        ));
    }
    if !report.guessed.is_empty() {
        warnings.push(format!(
            "not in the dictionary, pronunciation guessed from spelling (add them to \"pronunciations\" or install espeak-ng): {}",
            report.guessed.join(", ")
        ));
    }
    if !report.dropped.is_empty() {
        warnings.push(format!(
            "could not pronounce, skipped: {}",
            report.dropped.join(", ")
        ));
    }
    warnings
}

fn ort_error<E: std::fmt::Display>(error: E) -> anyhow::Error {
    anyhow::anyhow!("ONNX Runtime: {error}")
}

// ONNX Runtime allows exactly one environment per process, ever: building a second one fails even
// after the first is dropped. Every ort user in the process must share this one.
static ORT_ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();

pub fn ort_environment(cache_dir: &Path) -> Result<&'static Environment> {
    ORT_ENVIRONMENT
        .get_or_init(|| {
            let library = runtime::library_path(cache_dir).map_err(|error| format!("{error:#}"))?;
            ort::init_from(&library)
                .map_err(|error| format!("loading {}: {error}", library.display()))?
                .with_name("framex")
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|error| anyhow!("ONNX Runtime: {error}"))
}

/// Kokoro pads each chunk with ~0.5 s of its own silence. Cutting it lets
/// `pause_between_sentences_seconds` and the narration silences mean exactly what they say.
/// Cuts land in frames 40 dB below peak, plus a 50 ms margin that keeps soft onsets and breaths.
fn trim_to_voice(waveform: &[f32]) -> std::ops::Range<usize> {
    const MARGIN_FRAMES: usize = 2;
    let voiced = VoicedFrames::measure(waveform);
    let (Some(first), Some(last)) = (
        voiced.is_voiced.iter().position(|v| *v),
        voiced.is_voiced.iter().rposition(|v| *v),
    ) else {
        return 0..waveform.len();
    };
    let start = first.saturating_sub(MARGIN_FRAMES) * SAMPLES_PER_DURATION_UNIT;
    let end = ((last + 1 + MARGIN_FRAMES) * SAMPLES_PER_DURATION_UNIT).min(waveform.len());
    start..end
}

/// Kokoro gives a pause before a comma or full stop to the word's last phoneme, so predicted word
/// ends run into the silence. Trimming to the last voiced 25 ms frame puts ends where speech stops.
struct VoicedFrames {
    is_voiced: Vec<bool>,
}

impl VoicedFrames {
    const SILENCE_BELOW_PEAK_DB: f32 = 40.0;

    fn measure(waveform: &[f32]) -> Self {
        let frame_energy: Vec<f32> = waveform
            .chunks(SAMPLES_PER_DURATION_UNIT)
            .map(|frame| frame.iter().map(|sample| sample * sample).sum::<f32>() / frame.len() as f32)
            .collect();
        let peak = frame_energy.iter().copied().fold(0.0, f32::max);
        let threshold = peak * 10f32.powf(-Self::SILENCE_BELOW_PEAK_DB / 10.0);
        Self {
            is_voiced: frame_energy.iter().map(|energy| *energy >= threshold).collect(),
        }
    }

    fn trim_trailing_silence(&self, start_sample: f64, end_sample: f64) -> f64 {
        let frame = SAMPLES_PER_DURATION_UNIT as f64;
        let first_frame = (start_sample / frame).floor() as usize;
        let last_frame = ((end_sample / frame).ceil() as usize).min(self.is_voiced.len());
        (first_frame..last_frame)
            .rev()
            .find(|index| self.is_voiced[*index])
            .map_or(end_sample, |index| ((index + 1) as f64 * frame).min(end_sample))
    }
}
