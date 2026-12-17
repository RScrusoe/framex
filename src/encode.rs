use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::sync_channel;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use tiny_skia::Pixmap;

use crate::scene::Scene;

/// Frames render in parallel batches while the previous batch streams to ffmpeg.
const BATCH: usize = 48;

pub struct Quality {
    pub preview: bool,
}

pub struct Voice {
    pub file: PathBuf,
    pub volume: f32,
}

pub struct Music {
    pub file: PathBuf,
    pub volume: f32,
    pub duck_under_voice: bool,
    pub loop_music: bool,
    pub fade_in_seconds: f64,
    pub fade_out_seconds: f64,
    pub skip_first_seconds: f64,
}

#[derive(Default)]
pub struct AudioMix {
    pub voice: Option<Voice>,
    pub music: Option<Music>,
}

pub struct RenderReport {
    pub output: PathBuf,
    pub duration_seconds: f64,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    pub render_seconds: f64,
}

pub fn render_video(scene: &Scene, mix: &AudioMix, out: &Path, quality: Quality) -> Result<RenderReport> {
    let started = Instant::now();
    let mut ffmpeg = encoder_command(scene, mix, out, &quality)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting ffmpeg (is it installed?)")?;
    let mut stdin = ffmpeg.stdin.take().context("ffmpeg stdin")?;
    let total = scene.frame_count();

    let write_result = std::thread::scope(|s| -> Result<()> {
        let (tx, rx) = sync_channel::<Vec<Pixmap>>(2);
        s.spawn(move || {
            for first in (0..total).step_by(BATCH) {
                let batch: Vec<Pixmap> =
                    (first..(first + BATCH).min(total)).into_par_iter().map(|f| scene.render_frame(f)).collect();
                if tx.send(batch).is_err() {
                    return;
                }
            }
        });
        let mut written = 0;
        for batch in rx {
            for frame in &batch {
                stdin.write_all(frame.data()).context("writing frame to ffmpeg")?;
            }
            written += batch.len();
            eprint!("\rframex: {written}/{total} frames");
        }
        Ok(())
    });
    drop(stdin);
    let output = ffmpeg.wait_with_output().context("waiting for ffmpeg")?;
    eprintln!();
    if !output.status.success() {
        bail!("ffmpeg failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    write_result?;

    let secs = started.elapsed().as_secs_f64();
    eprintln!(
        "framex: wrote {} ({:.1}s video in {:.1}s, {:.1}x realtime)",
        out.display(),
        scene.duration,
        secs,
        scene.duration / secs
    );
    Ok(RenderReport {
        output: out.to_path_buf(),
        duration_seconds: scene.duration,
        frames: total,
        width: scene.width,
        height: scene.height,
        render_seconds: secs,
    })
}

fn encoder_command(scene: &Scene, mix: &AudioMix, out: &Path, quality: &Quality) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgba"])
        .args(["-s", &format!("{}x{}", scene.width, scene.height)])
        .args(["-r", &scene.fps.to_string(), "-i", "-"]);
    add_audio(&mut cmd, mix, scene.duration);
    let bitrate = if quality.preview { "2M" } else { bitrate_for(scene) };
    if cfg!(target_os = "macos") {
        cmd.args(["-c:v", "h264_videotoolbox", "-b:v", bitrate]);
    } else {
        cmd.args(["-c:v", "libx264", "-preset", if quality.preview { "ultrafast" } else { "medium" }, "-b:v", bitrate]);
    }
    cmd.args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"])
        .args(["-t", &format!("{:.3}", scene.duration)])
        .arg(out);
    cmd
}

fn add_audio(cmd: &mut Command, mix: &AudioMix, duration: f64) {
    let mut filters = Vec::new();
    let mut next_input = 1;
    if let Some(voice) = &mix.voice {
        cmd.arg("-i").arg(&voice.file);
        filters.push(format!("[{next_input}:a]volume={}[voice]", voice.volume));
        next_input += 1;
    }
    if let Some(music) = &mix.music {
        if music.loop_music {
            cmd.args(["-stream_loop", "-1"]);
        }
        if music.skip_first_seconds > 0.0 {
            cmd.args(["-ss", &format!("{:.3}", music.skip_first_seconds)]);
        }
        cmd.arg("-i").arg(&music.file);
        let mut chain = format!("[{next_input}:a]volume={}", music.volume);
        if music.fade_in_seconds > 0.0 {
            chain += &format!(",afade=t=in:d={:.3}", music.fade_in_seconds);
        }
        if music.fade_out_seconds > 0.0 {
            let start = (duration - music.fade_out_seconds).max(0.0);
            chain += &format!(",afade=t=out:st={start:.3}:d={:.3}", music.fade_out_seconds);
        }
        filters.push(chain + "[music]");
    }
    let output = match (&mix.voice, &mix.music) {
        (None, None) => return,
        (Some(_), None) => "voice",
        (None, Some(_)) => "music",
        (Some(_), Some(music)) => {
            let music_label = if music.duck_under_voice {
                filters.push("[voice]asplit=2[voice][sidechain]".into());
                // Ratio and release chosen so music dips clearly under speech but swells back between sentences.
                filters.push(
                    "[music][sidechain]sidechaincompress=threshold=0.03:ratio=8:attack=15:release=350[ducked]".into(),
                );
                "ducked"
            } else {
                "music"
            };
            filters.push(format!("[voice][{music_label}]amix=inputs=2:duration=longest:normalize=0[mixed]"));
            "mixed"
        }
    };
    // Inputs can carry odd channel layouts (e.g. float WAVs tagged "1 channels (FL)") that the AAC encoder rejects.
    filters.push(format!("[{output}]aformat=sample_rates=48000:channel_layouts=stereo[audio_out]"));
    cmd.args(["-filter_complex", &filters.join(";")])
        .args(["-map", "0:v", "-map", "[audio_out]", "-c:a", "aac", "-b:a", "192k"]);
}

fn bitrate_for(scene: &Scene) -> &'static str {
    match scene.width.max(scene.height) {
        0..=1280 => "6M",
        1281..=1920 => "10M",
        _ => "25M",
    }
}

pub fn write_still(scene: &Scene, at: f64, out: &Path) -> Result<()> {
    let frame = ((at * scene.fps as f64).round() as usize).min(scene.frame_count().saturating_sub(1));
    scene.render_frame(frame).save_png(out).with_context(|| format!("writing {}", out.display()))?;
    eprintln!("framex: wrote {} (t={:.2}s, frame {frame})", out.display(), frame as f64 / scene.fps as f64);
    Ok(())
}
