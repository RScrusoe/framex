//! misaki's pronunciation dictionaries and part-of-speech tagger weights, downloaded on first
//! narration from the exact upstream commit the vendored misaki-rs 0.12.0 was published from.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::download;

const UPSTREAM_COMMIT: &str = "d3424a90921b72fd16a3d04703ec4ae64e87e82c";
const SHARED_FILES: [&str; 2] = ["tagger.bin", "tagger_labels.txt"];

fn directory(cache_dir: &Path) -> PathBuf {
    cache_dir.join(format!("misaki-{}", &UPSTREAM_COMMIT[..12]))
}

fn files_for(british: bool) -> Vec<&'static str> {
    let lexicons = if british {
        ["gb_gold.json", "gb_silver.json"]
    } else {
        ["us_gold.json", "us_silver.json"]
    };
    SHARED_FILES.into_iter().chain(lexicons).collect()
}

/// Downloads the files the accent needs, if missing, and points misaki at them.
pub fn ensure(cache_dir: &Path, british: bool) -> Result<()> {
    let directory = directory(cache_dir);
    for file in files_for(british) {
        download::ensure_file(
            &format!("https://raw.githubusercontent.com/MicheleYin/misaki-rs/{UPSTREAM_COMMIT}/data/{file}"),
            &directory.join(file),
            &format!("pronunciation data {file}"),
        )?;
    }
    misaki_rs::data::set_data_dir(directory);
    Ok(())
}

pub fn is_downloaded(cache_dir: &Path) -> bool {
    let directory = directory(cache_dir);
    files_for(false).into_iter().chain(files_for(true)).all(|file| directory.join(file).is_file())
}
