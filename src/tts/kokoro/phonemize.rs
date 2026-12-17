//! Text -> words with misaki phonemes.
//!
//! Lookup order for each word: user `pronunciations` map, misaki's embedded
//! gold/silver lexicons (plus its number/abbreviation rules), then for
//! out-of-dictionary words an optional `espeak-ng` *subprocess* (never linked:
//! it is GPL), then a built-in letter-to-sound guess.

use std::collections::HashMap;
use std::process::Command;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use misaki_rs::fallback::FallbackError;
use misaki_rs::{Fallback, G2P, Language};
use regex::Regex;

const MISAKI_UNKNOWN: &str = "❓";

/// One spoken word, with any punctuation that follows it attached.
#[derive(Debug, Clone, Default)]
pub(crate) struct PhonemizedWord {
    pub text: String,
    pub phonemes: String,
    pub boundary: Boundary,
}

/// Where a word ends, from misaki's (spaCy-compatible) punctuation tags, so
/// that abbreviations such as "Dr." or "e.g." never count as sentence ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Boundary {
    #[default]
    None,
    Clause,
    Sentence,
}

#[derive(Debug, Default)]
pub(crate) struct OovReport {
    pub espeak: Vec<String>,
    pub guessed: Vec<String>,
    pub dropped: Vec<String>,
}

pub(crate) struct Phonemizer {
    g2p: G2P,
    espeak_words: Arc<Mutex<Vec<String>>>,
}

impl Phonemizer {
    pub fn new(british: bool, use_espeak_if_available: bool) -> Self {
        let language = if british {
            Language::EnglishGB
        } else {
            Language::EnglishUS
        };
        let espeak_words = Arc::new(Mutex::new(Vec::new()));
        let fallback: Option<Box<dyn Fallback>> = if use_espeak_if_available {
            EspeakSubprocess::detect(british, espeak_words.clone())
                .map(|espeak| Box::new(espeak) as Box<dyn Fallback>)
        } else {
            None
        };
        Self {
            g2p: G2P::with_fallback(language, fallback),
            espeak_words,
        }
    }

    pub fn phonemize(
        &self,
        text: &str,
        pronunciations: &HashMap<String, String>,
        report: &mut OovReport,
    ) -> Result<Vec<PhonemizedWord>> {
        let text = self.apply_pronunciations(text, pronunciations)?;
        self.espeak_words
            .lock()
            .expect("espeak log poisoned")
            .clear();
        let (_, tokens) = self
            .g2p
            .g2p(&text)
            .map_err(|error| anyhow::anyhow!("phonemizing {text:?}: {error}"))?;
        report
            .espeak
            .append(&mut self.espeak_words.lock().expect("espeak log poisoned"));

        let mut words: Vec<PhonemizedWord> = Vec::new();
        let mut current = PhonemizedWord::default();
        for token in tokens {
            current.text.push_str(&token.text);
            match token.tag.as_str() {
                "." => current.boundary = Boundary::Sentence,
                "," | ":" if current.boundary == Boundary::None => {
                    current.boundary = Boundary::Clause
                }
                _ => {}
            }
            let phonemes = match token.phonemes {
                Some(phonemes) => phonemes,
                None => {
                    let guess = self.guess_unknown_word(&token.text);
                    if guess.is_empty() {
                        report.dropped.push(token.text.clone());
                    } else {
                        report.guessed.push(token.text.clone());
                    }
                    guess
                }
            };
            if phonemes.contains(MISAKI_UNKNOWN) {
                report.dropped.push(token.text.clone());
            }
            current
                .phonemes
                .push_str(&phonemes.replace(MISAKI_UNKNOWN, ""));
            if !token.whitespace.is_empty() {
                push_word(&mut words, std::mem::take(&mut current));
            }
        }
        push_word(&mut words, current);
        Ok(words)
    }

    /// Rewrites user-specified words into misaki's `[word](/phonemes/)` form.
    /// A value wrapped in slashes is phonemes; anything else is a respelling
    /// that is phonemized on its own (e.g. "framex" -> "frame ex").
    fn apply_pronunciations(
        &self,
        text: &str,
        pronunciations: &HashMap<String, String>,
    ) -> Result<String> {
        let mut text = text.to_string();
        for (word, pronunciation) in pronunciations {
            let phonemes = match pronunciation
                .strip_prefix('/')
                .and_then(|inner| inner.strip_suffix('/'))
            {
                Some(phonemes) => phonemes.to_string(),
                None => self
                    .g2p
                    .g2p(pronunciation)
                    .map_err(|error| {
                        anyhow::anyhow!("phonemizing respelling {pronunciation:?}: {error}")
                    })?
                    .0
                    .replace(MISAKI_UNKNOWN, "")
                    .trim_end_matches(['.', ',', '!', '?', ';', ':'])
                    .to_string(),
            };
            let pattern = Regex::new(&format!(r"(?i)\b{}\b", regex::escape(word)))
                .with_context(|| format!("pronunciation key {word:?}"))?;
            text = pattern
                .replace_all(&text, |captures: &regex::Captures| {
                    format!("[{}](/{phonemes}/)", &captures[0])
                })
                .into_owned();
        }
        Ok(text)
    }

    /// Last-resort pronunciation for a word nothing else knew: cover it with
    /// the fewest dictionary words (>= 3 letters), sounding out the rest.
    fn guess_unknown_word(&self, word: &str) -> String {
        let letters: Vec<char> = word.to_lowercase().chars().collect();
        if !letters.iter().any(|letter| letter.is_alphabetic()) {
            return String::new();
        }
        let count = letters.len();
        let mut best: Vec<Option<(f32, String)>> = vec![None; count + 1];
        best[0] = Some((0.0, String::new()));
        for start in 0..count {
            let Some((cost_so_far, phonemes_so_far)) = best[start].clone() else {
                continue;
            };
            let mut relax = |end: usize, cost: f32, phonemes: &str| {
                let candidate_cost = cost_so_far + cost;
                if best[end]
                    .as_ref()
                    .is_none_or(|(existing, _)| candidate_cost < *existing)
                {
                    best[end] = Some((candidate_cost, format!("{phonemes_so_far}{phonemes}")));
                }
            };
            for end in (start + 3)..=count {
                let piece: String = letters[start..end].iter().collect();
                if let Some((phonemes, _)) = self.g2p.lexicon.get_word(&piece, "NN", None, None)
                    && !phonemes.is_empty()
                {
                    relax(end, 1.0, &phonemes);
                }
            }
            for (graphemes, phonemes) in LETTER_SOUNDS {
                let length = graphemes.chars().count();
                if start + length <= count
                    && letters[start..start + length]
                        .iter()
                        .copied()
                        .eq(graphemes.chars())
                {
                    relax(start + length, 0.8 * length as f32, phonemes);
                }
            }
            relax(start + 1, 2.0, "");
        }
        let phonemes = best[count]
            .take()
            .map(|(_, phonemes)| phonemes)
            .unwrap_or_default();
        if phonemes.contains(['ˈ', 'ˌ']) {
            phonemes
        } else {
            stress_first_vowel(&phonemes)
        }
    }
}

fn push_word(words: &mut Vec<PhonemizedWord>, word: PhonemizedWord) {
    if word.text.is_empty() {
        return;
    }
    let is_punctuation_only = !word.text.chars().any(char::is_alphanumeric);
    match words.last_mut() {
        Some(previous) if is_punctuation_only => {
            previous.text.push(' ');
            previous.text.push_str(&word.text);
            previous.phonemes.push(' ');
            previous.phonemes.push_str(&word.phonemes);
            previous.boundary = previous.boundary.max_with(word.boundary);
        }
        _ => words.push(word),
    }
}

impl Boundary {
    fn max_with(self, other: Boundary) -> Boundary {
        match (self, other) {
            (Boundary::Sentence, _) | (_, Boundary::Sentence) => Boundary::Sentence,
            (Boundary::Clause, _) | (_, Boundary::Clause) => Boundary::Clause,
            _ => Boundary::None,
        }
    }
}

fn stress_first_vowel(phonemes: &str) -> String {
    const VOWELS: &str = "aeiouæɑɐɒɔəɛɜɪʊʌAIOWYQᵊ";
    match phonemes
        .char_indices()
        .find(|(_, symbol)| VOWELS.contains(*symbol))
    {
        Some((index, _)) => format!("{}ˈ{}", &phonemes[..index], &phonemes[index..]),
        None => phonemes.to_string(),
    }
}

/// Grapheme -> misaki phoneme guesses, longest first within each letter.
const LETTER_SOUNDS: &[(&str, &str)] = &[
    ("tion", "ʃən"),
    ("sion", "ʒən"),
    ("ough", "O"),
    ("igh", "I"),
    ("ture", "ʧəɹ"),
    ("sh", "ʃ"),
    ("ch", "ʧ"),
    ("th", "θ"),
    ("ph", "f"),
    ("ck", "k"),
    ("ng", "ŋ"),
    ("qu", "kw"),
    ("wh", "w"),
    ("ee", "i"),
    ("ea", "i"),
    ("oo", "u"),
    ("ai", "A"),
    ("ay", "A"),
    ("oa", "O"),
    ("ou", "W"),
    ("ow", "O"),
    ("oi", "Y"),
    ("oy", "Y"),
    ("ar", "ɑɹ"),
    ("er", "əɹ"),
    ("ir", "ɜɹ"),
    ("or", "ɔɹ"),
    ("ur", "ɜɹ"),
    ("ia", "iə"),
    ("a", "æ"),
    ("b", "b"),
    ("c", "k"),
    ("d", "d"),
    ("e", "ɛ"),
    ("f", "f"),
    ("g", "ɡ"),
    ("h", "h"),
    ("i", "ɪ"),
    ("j", "ʤ"),
    ("k", "k"),
    ("l", "l"),
    ("m", "m"),
    ("n", "n"),
    ("o", "ɑ"),
    ("p", "p"),
    ("q", "k"),
    ("r", "ɹ"),
    ("s", "s"),
    ("t", "t"),
    ("u", "ʌ"),
    ("v", "v"),
    ("w", "w"),
    ("x", "ks"),
    ("y", "i"),
    ("z", "z"),
];

/// Runs the `espeak-ng` binary for one out-of-dictionary word and converts its
/// IPA to misaki symbols (port of misaki's `EspeakFallback` E2M table).
struct EspeakSubprocess {
    british: bool,
    used_for: Arc<Mutex<Vec<String>>>,
}

impl EspeakSubprocess {
    fn detect(british: bool, used_for: Arc<Mutex<Vec<String>>>) -> Option<Self> {
        let available = Command::new("espeak-ng")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success());
        available.then_some(Self { british, used_for })
    }

    fn convert_to_misaki(&self, ipa: &str) -> String {
        const E2M: &[(&str, &str)] = &[
            ("ʔˌn\u{0329}", "ʔn"),
            ("ʔn\u{0329}", "ʔn"),
            ("a^ɪ", "I"),
            ("aɪ", "I"),
            ("a^ʊ", "W"),
            ("aʊ", "W"),
            ("d^ʒ", "ʤ"),
            ("dʒ", "ʤ"),
            ("e^ɪ", "A"),
            ("eɪ", "A"),
            ("t^ʃ", "ʧ"),
            ("tʃ", "ʧ"),
            ("ɔ^ɪ", "Y"),
            ("ɔɪ", "Y"),
            ("ə^l", "ᵊl"),
            ("ʲo", "jo"),
            ("ʲə", "jə"),
            ("ʲ", ""),
            ("ɚ", "əɹ"),
            ("r", "ɹ"),
            ("x", "k"),
            ("ç", "k"),
            ("ɐ", "ə"),
            ("ɬ", "l"),
            ("\u{0303}", ""),
        ];
        let mut phonemes = ipa.trim().to_string();
        for (espeak, misaki) in E2M {
            phonemes = phonemes.replace(espeak, misaki);
        }
        let mut syllabic = String::with_capacity(phonemes.len());
        let symbols: Vec<char> = phonemes.chars().collect();
        let mut index = 0;
        while index < symbols.len() {
            if symbols.get(index + 1) == Some(&'\u{0329}') && !symbols[index].is_whitespace() {
                syllabic.push('ᵊ');
                syllabic.push(symbols[index]);
                index += 2;
            } else {
                if symbols[index] != '\u{0329}' {
                    syllabic.push(symbols[index]);
                }
                index += 1;
            }
        }
        phonemes = syllabic;
        phonemes = if self.british {
            phonemes
                .replace("e^ə", "ɛː")
                .replace("eə", "ɛː")
                .replace("iə", "ɪə")
                .replace("ə^ʊ", "Q")
                .replace("əʊ", "Q")
        } else {
            phonemes
                .replace("o^ʊ", "O")
                .replace("oʊ", "O")
                .replace("ɜːɹ", "ɜɹ")
                .replace("ɜː", "ɜɹ")
                .replace("ɪə", "iə")
                .replace('ː', "")
        };
        phonemes
            .replace('o', "ɔ")
            .replace('ɾ', "T")
            .replace('ʔ', "t")
            .replace('^', "")
    }
}

impl Fallback for EspeakSubprocess {
    fn phonemize(&self, word: &str) -> Result<String, FallbackError> {
        let voice = if self.british { "en-gb" } else { "en-us" };
        let output = Command::new("espeak-ng")
            .args(["-q", "--ipa", "--tie=^", "-v", voice, "--", word])
            .output()
            .map_err(|error| FallbackError::Espeak {
                word: word.to_string(),
                error: error.to_string(),
            })?;
        let ipa = String::from_utf8_lossy(&output.stdout).replace('\n', " ");
        if !output.status.success() || ipa.trim().is_empty() {
            return Err(FallbackError::NoPhonemes {
                word: word.to_string(),
            });
        }
        self.used_for
            .lock()
            .map_err(|error| FallbackError::MutexPoisoned(error.to_string()))?
            .push(word.to_string());
        Ok(self.convert_to_misaki(&ipa))
    }
}
