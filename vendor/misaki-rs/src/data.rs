//! framex patch: the lexicons and tagger weights are read at runtime from a directory set by
//! the host (framex downloads them on first narration) instead of being embedded, which kept
//! ~19 MB out of the binary. File contents are identical to upstream's `data/` folder.

use crate::lexicon::PhonemeEntry;
use serde_json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Must be called before building a `G2P`; later calls are ignored.
pub fn set_data_dir(directory: PathBuf) {
    let _ = DATA_DIR.set(directory);
}

pub(crate) fn read_bytes(file_name: &str) -> Vec<u8> {
    let directory = DATA_DIR
        .get()
        .expect("misaki data directory not set; call misaki_rs::data::set_data_dir first");
    let path = directory.join(file_name);
    std::fs::read(&path).unwrap_or_else(|error| panic!("reading {}: {error}", path.display()))
}

fn load(file_name: &str) -> HashMap<String, PhonemeEntry> {
    serde_json::from_slice(&read_bytes(file_name))
        .unwrap_or_else(|error| panic!("parsing {file_name}: {error}"))
}

pub fn load_us_gold() -> HashMap<String, PhonemeEntry> {
    load("us_gold.json")
}

#[cfg(feature = "silver")]
pub fn load_us_silver() -> HashMap<String, PhonemeEntry> {
    load("us_silver.json")
}

#[cfg(not(feature = "silver"))]
pub fn load_us_silver() -> HashMap<String, PhonemeEntry> {
    HashMap::new()
}

#[cfg(feature = "gb")]
pub fn load_gb_gold() -> HashMap<String, PhonemeEntry> {
    load("gb_gold.json")
}

#[cfg(all(feature = "gb", feature = "silver"))]
pub fn load_gb_silver() -> HashMap<String, PhonemeEntry> {
    load("gb_silver.json")
}

#[cfg(all(feature = "gb", not(feature = "silver")))]
pub fn load_gb_silver() -> HashMap<String, PhonemeEntry> {
    HashMap::new()
}
