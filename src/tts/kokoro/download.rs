//! Model downloads via the system `curl` (present on macOS, Linux and Windows 10+), which keeps a
//! TLS stack out of the binary. Files stream to `<file>.part` and are renamed when complete, so an
//! interrupted download is never mistaken for a finished one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

/// Returns `destination`, downloading `url` into it first when it is missing.
pub fn ensure_file(url: &str, destination: &Path, label: &str) -> Result<PathBuf> {
    if destination.is_file() {
        return Ok(destination.to_path_buf());
    }
    let parent = destination.parent().context("download destination has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;

    let mut partial = destination.as_os_str().to_owned();
    partial.push(".part");
    let partial = PathBuf::from(partial);
    eprintln!("framex: downloading {label} (one time) from {url}");
    let status = Command::new("curl")
        .args(["--fail", "--location", "--retry", "3", "--progress-bar", "--output"])
        .arg(&partial)
        .arg(url)
        .status()
        .context("running curl (needed to download models; install curl and retry)")?;
    if !status.success() {
        let _ = fs::remove_file(&partial);
        bail!("downloading {label} from {url} failed (curl exit status {status})");
    }
    fs::rename(&partial, destination).with_context(|| format!("moving {} into place", destination.display()))?;
    Ok(destination.to_path_buf())
}
