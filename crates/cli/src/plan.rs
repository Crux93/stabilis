// SPDX-License-Identifier: GPL-3.0-or-later
//! `stabilis plan`: the crop and smoothing a clip would get, without rendering it.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use nalgebra::UnitQuaternion;
use rayon::prelude::*;
use stabilis_core::CameraModel;
use stabilis_core::path::{PathParams, Plan, plan, recorded_view, required_zoom, smooth};
use stabilis_sony::{SonyModel, SonyOptions, read_clip, summarize};

#[derive(clap::Args)]
pub struct Args {
    /// Clips to plan. Only the metadata track is read.
    #[arg(required = true)]
    clips: Vec<PathBuf>,
    /// Smoothing of the camera path, seconds.
    #[arg(long, default_value_t = 0.5)]
    sigma: f64,
    /// Largest crop (zoom) allowed.
    #[arg(long, default_value_t = 1.3)]
    max_zoom: f64,
    /// First frame of the part that is used.
    #[arg(long, default_value_t = 0)]
    start: usize,
    /// Number of frames (default: to the end).
    #[arg(long)]
    count: Option<usize>,
}

/// RMS of the path's motion faster than 1 Hz and of its frame-to-frame change
/// of speed, in recorded pixels at the picture's centre.
fn unsteadiness(
    path: &[UnitQuaternion<f64>],
    focal: &[f64],
    fps: f64,
    frames: &std::ops::Range<usize>,
) -> (f64, f64) {
    let slow = smooth(path, 0.1325 * fps);
    let fast: Vec<_> = path
        .iter()
        .zip(&slow)
        .zip(focal)
        .map(|((p, s), f)| (s.inverse() * p).scaled_axis().xy() * *f)
        .collect();
    let part = &fast[frames.clone()];
    let rms = |sum: f64, n: usize| (sum / n.max(1) as f64).sqrt();
    let shake = rms(part.iter().map(|v| v.norm_squared()).sum(), part.len());
    let jitter = rms(
        part.windows(3)
            .map(|w| (w[2] - w[1] * 2.0 + w[0]).norm_squared())
            .sum(),
        part.len().saturating_sub(2),
    );
    (shake, jitter)
}

fn one(path: &Path, args: &Args) -> Result<String, String> {
    let clip = read_clip(path).map_err(|e| e.to_string())?;
    let summary = summarize(&clip);
    let model = SonyModel::new(&clip, &SonyOptions::new((3840.0, 2160.0)))?;
    let n = model.frame_count();
    let end = args
        .count
        .map_or(n, |c| args.start.saturating_add(c).min(n));
    let frames = args.start..end;
    if frames.is_empty() {
        return Err(format!(
            "no frames from {} on: the clip has {n}",
            args.start
        ));
    }
    let fps = summary.fps.ok_or("unknown frame rate")?;
    let params = PathParams {
        sigma_s: args.sigma,
        max_zoom: args.max_zoom,
        fps,
        keep_above_hz: summary.mode.keep_above_hz(),
    };
    let ranges = std::slice::from_ref(&frames);
    let free = plan(
        &model,
        &PathParams {
            max_zoom: 3.0,
            ..params.clone()
        },
        ranges,
    );
    let limited = plan(&model, &params, ranges);
    let base: Vec<f64> = (0..n).map(|k| model.base_focal(k)).collect();
    let recorded: Vec<_> = (0..n).map(|k| recorded_view(&model, k)).collect();
    let mut need: Vec<f64> = frames
        .clone()
        .into_par_iter()
        .map(|k| required_zoom(&model, k, &free.views[k], base[k]))
        .collect();
    need.sort_by(f64::total_cmp);
    let q = |p: f64| need[((need.len() - 1) as f64 * p) as usize];
    let show = |p: &Plan| {
        let (shake, jitter) = unsteadiness(&p.views, &base, fps, &frames);
        format!(
            "{:.3} ({:3.0}% reduced) shake {shake:6.2} jitter {jitter:5.2}",
            p.zoom,
            p.reduced * 100.0
        )
    };
    let (shake, jitter) = unsteadiness(&recorded, &base, fps, &frames);
    Ok(format!(
        "{:5} frames  {:14}  recorded: shake {shake:6.2} jitter {jitter:5.2}  free crop {}  limited {}  per-frame crop p50 {:.3} p90 {:.3} p95 {:.3} p98 {:.3} p99 {:.3}",
        frames.len(),
        summary.mode.label(),
        show(&free),
        show(&limited),
        q(0.5),
        q(0.9),
        q(0.95),
        q(0.98),
        q(0.99),
    ))
}

pub fn run(args: Args) -> Result<()> {
    let mut failed = 0;
    for path in &args.clips {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match one(path, &args) {
            Ok(line) => println!("{name}: {line}"),
            Err(e) => {
                eprintln!("{name}: {e}");
                failed += 1;
            }
        }
    }
    if failed > 0 {
        bail!(
            "{failed} of {} clips could not be planned",
            args.clips.len()
        );
    }
    Ok(())
}
