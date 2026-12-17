use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};
use rustfft::{num_complex::Complex, FftPlanner};

pub const SAMPLE_RATE: u32 = 22_050;
const WINDOW: usize = 2048;
const MIN_HZ: f32 = 60.0;
const MAX_HZ: f32 = 8_000.0;

pub struct Samples {
    pub mono: Vec<f32>,
}

impl Samples {
    pub fn duration(&self) -> f64 {
        self.mono.len() as f64 / SAMPLE_RATE as f64
    }
}

/// Decodes any format ffmpeg understands into mono f32 — analysis only; the
/// original file is muxed into the output untouched.
pub fn decode(path: &Path) -> Result<Samples> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-ac", "1", "-ar", &SAMPLE_RATE.to_string(), "-f", "f32le", "-"])
        .output()
        .context("running ffmpeg (is it installed?)")?;
    if !output.status.success() {
        bail!("ffmpeg could not decode {}: {}", path.display(), String::from_utf8_lossy(&output.stderr));
    }
    let mono = output
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    Ok(Samples { mono })
}

/// Per-frame bar levels in 0..1: log-spaced FFT bands, normalised per band,
/// with fast attack / slow release so bars feel alive rather than jittery.
pub fn spectrum_bars(samples: &Samples, fps: u32, frames: usize, bars: usize) -> Vec<Vec<f32>> {
    let fft = FftPlanner::<f32>::new().plan_fft_forward(WINDOW);
    let hann: Vec<f32> = (0..WINDOW)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / WINDOW as f32).cos())
        .collect();
    let band_edges: Vec<usize> = (0..=bars)
        .map(|b| {
            let hz = MIN_HZ * (MAX_HZ / MIN_HZ).powf(b as f32 / bars as f32);
            ((hz / SAMPLE_RATE as f32) * WINDOW as f32).round() as usize
        })
        .collect();

    let mut raw: Vec<Vec<f32>> = Vec::with_capacity(frames);
    let mut buf = vec![Complex::new(0.0f32, 0.0); WINDOW];
    for frame in 0..frames {
        let center = (frame as f64 / fps as f64 * SAMPLE_RATE as f64) as isize;
        for (i, slot) in buf.iter_mut().enumerate() {
            let idx = center - WINDOW as isize / 2 + i as isize;
            let s = if idx >= 0 { samples.mono.get(idx as usize).copied().unwrap_or(0.0) } else { 0.0 };
            *slot = Complex::new(s * hann[i], 0.0);
        }
        fft.process(&mut buf);
        let levels = (0..bars)
            .map(|b| {
                let lo = band_edges[b];
                let hi = band_edges[b + 1].max(lo + 1);
                let energy = buf[lo..hi].iter().map(|c| c.norm()).fold(0.0f32, f32::max);
                (1.0 + energy).ln()
            })
            .collect();
        raw.push(levels);
    }

    let mut peaks = vec![1e-6f32; bars];
    for levels in &raw {
        for (p, l) in peaks.iter_mut().zip(levels) {
            *p = p.max(*l);
        }
    }
    let mut smoothed = vec![0.0f32; bars];
    raw.into_iter()
        .map(|levels| {
            for ((s, l), p) in smoothed.iter_mut().zip(levels).zip(&peaks) {
                let target = (l / p).clamp(0.0, 1.0).powf(1.5);
                *s = if target > *s { target } else { *s * 0.82 + target * 0.18 };
            }
            smoothed.clone()
        })
        .collect()
}
