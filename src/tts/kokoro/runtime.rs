//! ONNX Runtime is loaded as a shared library downloaded on first narration, so the framex
//! binary stays small and people who never use narration never download it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use super::download;

/// Must provide ONNX Runtime C API 23 or newer (the `api-23` feature of `ort`).
const VERSION: &str = "1.23.2";

struct Build {
    archive: String,
    library: String,
}

fn build_for_this_platform() -> Result<Build> {
    let (platform, extension, library) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => ("osx-arm64", "tgz", format!("libonnxruntime.{VERSION}.dylib")),
        ("macos", "x86_64") => ("osx-x86_64", "tgz", format!("libonnxruntime.{VERSION}.dylib")),
        ("linux", "x86_64") => ("linux-x64", "tgz", format!("libonnxruntime.so.{VERSION}")),
        ("linux", "aarch64") => ("linux-aarch64", "tgz", format!("libonnxruntime.so.{VERSION}")),
        ("windows", "x86_64") => ("win-x64", "zip", "onnxruntime.dll".to_string()),
        ("windows", "aarch64") => ("win-arm64", "zip", "onnxruntime.dll".to_string()),
        (os, arch) => bail!("narration is not supported on {os}/{arch}: no ONNX Runtime build for it"),
    };
    Ok(Build { archive: format!("onnxruntime-{platform}-{VERSION}.{extension}"), library })
}

/// Path of the ONNX Runtime shared library, downloading and unpacking it first if missing.
pub fn library_path(cache_dir: &Path) -> Result<PathBuf> {
    let build = build_for_this_platform()?;
    let directory = cache_dir.join(format!("onnxruntime-{VERSION}"));
    let library = directory.join(&build.library);
    if library.is_file() {
        return Ok(library);
    }
    let archive = download::ensure_file(
        &format!("https://github.com/microsoft/onnxruntime/releases/download/v{VERSION}/{}", build.archive),
        &directory.join(&build.archive),
        &format!("ONNX Runtime {VERSION}"),
    )?;
    let unpacked = directory.join("unpacked");
    fs::create_dir_all(&unpacked)?;
    // bsdtar on macOS and Windows 10+ also reads .zip; GNU tar on Linux only needs .tgz.
    let status = Command::new("tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(&unpacked)
        .status()
        .context("running tar to unpack ONNX Runtime")?;
    if !status.success() {
        bail!("tar failed to unpack {}", archive.display());
    }
    let top = build.archive.trim_end_matches(".tgz").trim_end_matches(".zip");
    let extracted = unpacked.join(top).join("lib").join(&build.library);
    fs::rename(&extracted, &library)
        .with_context(|| format!("expected {} in the ONNX Runtime archive", extracted.display()))?;
    let _ = fs::remove_dir_all(&unpacked);
    let _ = fs::remove_file(&archive);
    Ok(library)
}

pub fn is_downloaded(cache_dir: &Path) -> bool {
    build_for_this_platform()
        .map(|build| cache_dir.join(format!("onnxruntime-{VERSION}")).join(build.library).is_file())
        .unwrap_or(false)
}
