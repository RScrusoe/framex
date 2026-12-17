use std::path::Path;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

use crate::timeline::{CaptionStyle, Captions, Loaded, Word, WordTiming};

const PAUSE_BREAK_SECS: f64 = 0.7;
const LINGER_SECS: f64 = 0.8;

pub struct CaptionLine {
    pub words: Vec<Word>,
    pub show_from: f64,
    pub show_until: f64,
}

pub fn lines(captions: &Captions, loaded: &Loaded, span: (f64, f64)) -> Result<Vec<CaptionLine>> {
    let to_words = |timings: &Vec<WordTiming>| timings.iter().map(WordTiming::to_word).collect::<Vec<Word>>();
    let max_chars = match captions.style {
        CaptionStyle::SingleWord => 1,
        _ => captions.max_characters_per_line,
    };
    let grouped = if let Some(lines) = &captions.lines {
        lines.iter().map(to_words).collect()
    } else {
        let words = if captions.from_narration {
            loaded.narration_words.clone()
        } else if let Some(words) = &captions.words {
            to_words(words)
        } else if let Some(file) = &captions.words_file {
            read_words_file(&loaded.resolve(file))?
        } else if let Some(text) = &captions.text {
            spread_evenly(text, span)
        } else {
            Vec::new()
        };
        group_into_lines(words, max_chars)
    };
    Ok(schedule(grouped, span.1))
}

fn schedule(grouped: Vec<Vec<Word>>, span_end: f64) -> Vec<CaptionLine> {
    let grouped: Vec<Vec<Word>> = grouped.into_iter().filter(|l| !l.is_empty()).collect();
    let starts: Vec<f64> = grouped.iter().map(|l| l[0].1).collect();
    grouped
        .into_iter()
        .enumerate()
        .map(|(i, words)| {
            let last_end = words.last().map(|w| w.2).unwrap_or(0.0);
            let next_start = starts.get(i + 1).copied().unwrap_or(f64::MAX);
            CaptionLine {
                show_from: words[0].1,
                show_until: (last_end + LINGER_SECS).min(next_start).min(span_end),
                words,
            }
        })
        .collect()
}

fn group_into_lines(words: Vec<Word>, max_chars: usize) -> Vec<Vec<Word>> {
    let mut lines: Vec<Vec<Word>> = Vec::new();
    let mut current: Vec<Word> = Vec::new();
    let mut chars = 0;
    for word in words {
        let starts_new_line = match current.last() {
            None => false,
            Some(prev) => {
                let sentence_end = prev.0.ends_with(['.', '?', '!']) && current.len() >= 3;
                chars + 1 + word.0.chars().count() > max_chars
                    || word.1 - prev.2 > PAUSE_BREAK_SECS
                    || sentence_end
            }
        };
        if starts_new_line {
            lines.push(std::mem::take(&mut current));
            chars = 0;
        }
        chars += word.0.chars().count() + usize::from(chars > 0);
        current.push(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Approximate timings for when no transcript timing exists: each word gets
/// time proportional to its length (+1 for the gap).
fn spread_evenly(text: &str, (start, end): (f64, f64)) -> Vec<Word> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    spread(&tokens, start, end)
}

fn spread(tokens: &[&str], start: f64, end: f64) -> Vec<Word> {
    let weights: Vec<f64> = tokens.iter().map(|w| w.chars().count() as f64 + 1.0).collect();
    let total: f64 = weights.iter().sum();
    let mut at = start;
    tokens
        .iter()
        .zip(weights)
        .map(|(w, weight)| {
            let len = (end - start) * weight / total;
            let word = (w.to_string(), at, at + len);
            at += len;
            word
        })
        .collect()
}

#[derive(Deserialize)]
struct WhisperFile {
    transcription: Vec<WhisperSegment>,
}

#[derive(Deserialize)]
struct WhisperSegment {
    offsets: WhisperOffsets,
    text: String,
}

#[derive(Deserialize)]
struct WhisperOffsets {
    from: u64,
    to: u64,
}

/// Accepts whisper.cpp `-oj` output (ideally with `-ml 1 -sow` for per-word
/// segments) or a JSON array of word timings (`["word", start, end]` or objects).
pub fn read_words_file(path: &Path) -> Result<Vec<Word>> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    if let Ok(words) = serde_json::from_str::<Vec<WordTiming>>(&raw) {
        return Ok(words.iter().map(WordTiming::to_word).collect());
    }
    let whisper: WhisperFile = serde_json::from_str(&raw).with_context(|| {
        format!("{}: expected whisper.cpp JSON or a JSON array of word timings", path.display())
    })?;
    let mut words = Vec::new();
    for seg in whisper.transcription {
        let text = seg.text.trim();
        if text.is_empty() || (text.starts_with('[') && text.ends_with(']')) {
            continue;
        }
        let tokens: Vec<&str> = text.split_whitespace().collect();
        let (from, to) = (seg.offsets.from as f64 / 1000.0, seg.offsets.to as f64 / 1000.0);
        words.extend(spread(&tokens, from, to));
    }
    if words.is_empty() {
        bail!("{}: no words found", path.display());
    }
    Ok(merge_punctuation(words))
}

/// whisper sometimes emits punctuation as its own segment; attach it to the previous word.
fn merge_punctuation(words: Vec<Word>) -> Vec<Word> {
    let mut merged: Vec<Word> = Vec::with_capacity(words.len());
    for word in words {
        let is_punct = word.0.chars().all(|c| c.is_ascii_punctuation());
        match merged.last_mut() {
            Some(prev) if is_punct => {
                prev.0.push_str(&word.0);
                prev.2 = word.2;
            }
            _ => merged.push(word),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str, a: f64, b: f64) -> Word {
        (s.to_string(), a, b)
    }

    #[test]
    fn breaks_on_pause_and_length() {
        let words = vec![w("one", 0.0, 0.2), w("two", 0.2, 0.4), w("three", 2.0, 2.3), w("four", 2.3, 2.5)];
        let lines = group_into_lines(words, 32);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1][0].0, "three");

        let words = vec![w("aaaa", 0.0, 0.1), w("bbbb", 0.1, 0.2), w("cccc", 0.2, 0.3)];
        assert_eq!(group_into_lines(words, 9).len(), 2);
    }

    #[test]
    fn spread_covers_span() {
        let words = spread_evenly("a bb ccc", (1.0, 3.0));
        assert_eq!(words.first().unwrap().1, 1.0);
        assert!((words.last().unwrap().2 - 3.0).abs() < 1e-9);
    }

    #[test]
    fn reads_whisper_cpp_json() {
        let path = std::env::temp_dir().join("framex_whisper_test.json");
        let json = r#"{"transcription":[
            {"offsets":{"from":0,"to":400},"text":" Hello"},
            {"offsets":{"from":400,"to":450},"text":","},
            {"offsets":{"from":500,"to":900},"text":" world"},
            {"offsets":{"from":900,"to":1500},"text":" [BLANK_AUDIO]"}]}"#;
        std::fs::write(&path, json).unwrap();
        let words = read_words_file(&path).unwrap();
        let names: Vec<&str> = words.iter().map(|w| w.0.as_str()).collect();
        assert_eq!(names, ["Hello,", "world"]);
        assert!((words[0].2 - 0.45).abs() < 1e-9 && (words[1].1 - 0.5).abs() < 1e-9);
    }

    #[test]
    fn punctuation_joins_previous_word() {
        let merged = merge_punctuation(vec![w("hello", 0.0, 0.5), w(",", 0.5, 0.6), w("you", 0.6, 0.9)]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].0, "hello,");
    }
}
