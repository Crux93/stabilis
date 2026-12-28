// SPDX-License-Identifier: GPL-3.0-or-later
//! `stabilis render`: CPU reference renderer (and batch "prepare" mode).
//!
//! Decodes the clip with ffmpeg as 10-bit 4:2:2 planes, warps every plane
//! directly (so colour is never converted), and encodes ProRes 422 HQ.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use nalgebra::Vector2;
use rayon::prelude::*;
use stabilis_core::path::{PathParams, plan};
use stabilis_core::warp::{Grid, source_map};
use stabilis_sony::{SonyModel, SonyOptions, read_clip, summarize};

#[derive(clap::Args)]
pub struct Args {
    /// Source clip (Sony XAVC S / XAVC HS).
    clip: PathBuf,
    /// Output file (.mov, ProRes 422 HQ).
    out: PathBuf,
    /// Smoothing of the camera path, seconds.
    #[arg(long, default_value_t = 0.5)]
    sigma: f64,
    /// Largest crop (zoom) allowed.
    #[arg(long, default_value_t = 1.3)]
    max_zoom: f64,
    #[arg(long, default_value_t = 0)]
    start: usize,
    /// Number of frames (default: to the end).
    #[arg(long)]
    count: Option<usize>,
    /// Leave pitch and yaw faster than this (Hz) as recorded; 0 stabilizes
    /// everything (default: from the SteadyShot mode).
    #[arg(long)]
    keep_above: Option<f64>,
    /// Focal length (mm) of a lens that records none (no electronic contacts);
    /// a focal length recorded in the clip always wins.
    #[arg(long)]
    focal_length: Option<f64>,
}

struct Video {
    width: usize,
    height: usize,
    fps: f64,
    full_range: bool,
}

fn probe_video(path: &Path) -> Result<Video> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate,pix_fmt,color_range",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .context("running ffprobe")?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let s = &v["streams"][0];
    // ffmpeg converts these to 10-bit 4:2:2 without touching the levels
    let formats = ["yuv422p10le", "yuv420p10le", "yuv422p", "yuv420p"];
    if !s["pix_fmt"].as_str().is_some_and(|f| formats.contains(&f)) {
        bail!(
            "only {} sources are supported (got {})",
            formats.join(", "),
            s["pix_fmt"]
        );
    }
    let rate = s["r_frame_rate"].as_str().unwrap_or("25/1");
    let (num, den) = rate.split_once('/').unwrap_or((rate, "1"));
    Ok(Video {
        width: s["width"].as_u64().context("width")? as usize,
        height: s["height"].as_u64().context("height")? as usize,
        fps: num.parse::<f64>()? / den.parse::<f64>()?,
        full_range: s["color_range"].as_str() == Some("pc"),
    })
}

/// Catmull-Rom weights for fractional position `t ∈ [0, 1)`.
fn catmull_rom(t: f64) -> [f64; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

fn lanczos3(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        return 1.0;
    }
    if x.abs() >= 3.0 {
        return 0.0;
    }
    let px = std::f64::consts::PI * x;
    3.0 * px.sin() * (px / 3.0).sin() / (px * px)
}

/// Lanczos-3 sample of a plane at index-space position (x, y), edges clamped.
fn sample(plane: &[u16], w: usize, h: usize, x: f64, y: f64) -> u16 {
    let (fx, fy) = (x.floor(), y.floor());
    let (ix, iy) = (fx as isize, fy as isize);
    let mut wx = [0.0; 6];
    let mut wy = [0.0; 6];
    for k in 0..6 {
        wx[k] = lanczos3(x - (fx + k as f64 - 2.0));
        wy[k] = lanczos3(y - (fy + k as f64 - 2.0));
    }
    let (sx, sy): (f64, f64) = (wx.iter().sum(), wy.iter().sum());
    let mut acc = 0.0;
    for (j, wyj) in wy.iter().enumerate() {
        let row = (iy + j as isize - 2).clamp(0, h as isize - 1) as usize * w;
        let mut r = 0.0;
        for (i, wxi) in wx.iter().enumerate() {
            let col = (ix + i as isize - 2).clamp(0, w as isize - 1) as usize;
            r += f64::from(plane[row + col]) * wxi;
        }
        acc += r * wyj;
    }
    (acc / (sx * sy)).round().clamp(0.0, 1023.0) as u16
}

/// Coarse map on a ringed grid, upsampled with Catmull-Rom splines.
struct Map {
    grid: Grid,
    points: Vec<Vector2<f64>>,
}

impl Map {
    /// Recorded position (continuous pixel coordinates) at output point (x, y).
    fn at(&self, x: f64, y: f64) -> Vector2<f64> {
        let (gx, gy) = self.grid.locate(x, y);
        let (fx, fy) = (gx.floor(), gy.floor());
        let (wx, wy) = (catmull_rom(gx - fx), catmull_rom(gy - fy));
        let mut acc = Vector2::zeros();
        for (j, wyj) in wy.iter().enumerate() {
            let r = (fy as isize + j as isize - 1).clamp(0, self.grid.rows as isize - 1) as usize;
            for (i, wxi) in wx.iter().enumerate() {
                let c =
                    (fx as isize + i as isize - 1).clamp(0, self.grid.cols as isize - 1) as usize;
                acc += self.points[r * self.grid.cols + c] * (wxi * wyj);
            }
        }
        acc
    }
}

pub fn run(args: Args) -> Result<()> {
    let video = probe_video(&args.clip)?;
    let (w, h) = (video.width, video.height);
    let clip = read_clip(&args.clip)
        .with_context(|| format!("reading metadata of {}", args.clip.display()))?;
    let mut opts = SonyOptions::new((w as f64, h as f64));
    opts.focal_length_mm = args.focal_length;
    let model = SonyModel::new(&clip, &opts).map_err(anyhow::Error::msg)?;
    let n = clip.frames.len();
    let end = args
        .count
        .map_or(n, |c| args.start.saturating_add(c).min(n));
    let frames = args.start..end;
    if frames.is_empty() {
        bail!(
            "no frames to render: the clip has {n}, --start is {}",
            args.start
        );
    }

    let t0 = Instant::now();
    let params = PathParams {
        sigma_s: args.sigma,
        max_zoom: args.max_zoom,
        fps: video.fps,
        keep_above_hz: args.keep_above.map_or_else(
            || summarize(&clip).mode.keep_above_hz(),
            |hz| (hz > 0.0).then_some(hz),
        ),
    };
    let p = plan(&model, &params, std::slice::from_ref(&frames));
    eprintln!(
        "plan: zoom {:.3}, smoothing reduced on {:.0}% of the frames ({:.1?})",
        p.zoom,
        p.reduced * 100.0,
        t0.elapsed()
    );
    std::fs::write(
        args.out.with_extension("json"),
        serde_json::to_string_pretty(
            &serde_json::json!({"zoom": p.zoom, "sigma_s": params.sigma_s, "reduced": p.reduced, "focal_px": p.focals[frames.start], "keep_above_hz": params.keep_above_hz, "frames": [frames.start, frames.end]}),
        )?,
    )?;

    let mut dec = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&args.clip)
        .args([
            "-vf",
            &format!("select=gte(n\\,{})", frames.start),
            "-fps_mode",
            "passthrough",
            "-frames:v",
            &frames.len().to_string(),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "yuv422p10le",
            "-",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .context("starting ffmpeg decoder")?;
    let range = if video.full_range { "pc" } else { "tv" };
    let mut enc = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "yuv422p10le",
            "-s",
            &format!("{w}x{h}"),
            "-framerate",
            &video.fps.to_string(),
            "-color_range",
            range,
            "-i",
            "-",
        ])
        .args(if video.full_range {
            vec![
                "-vf",
                "scale=in_range=full:out_range=limited:flags=accurate_rnd",
            ]
        } else {
            vec![]
        })
        .args([
            "-c:v",
            "prores_ks",
            "-profile:v",
            "3",
            "-vendor",
            "apl0",
            "-pix_fmt",
            "yuv422p10le",
            "-color_range",
            "tv",
        ])
        .arg(&args.out)
        .stdin(Stdio::piped())
        .spawn()
        .context("starting ffmpeg encoder")?;
    let mut input = dec.stdout.take().unwrap();
    let mut output = enc.stdin.take().unwrap();

    let (cw, luma, chroma) = (w / 2, w * h, (w / 2) * h);
    let mut buf = vec![0u8; (luma + 2 * chroma) * 2];
    let mut planes = vec![0u16; luma + 2 * chroma];
    let mut out = vec![0u16; luma + 2 * chroma];
    let grid = Grid::ringed(w, h, 16);
    let started = Instant::now();
    for (k, frame) in frames.clone().enumerate() {
        input
            .read_exact(&mut buf)
            .with_context(|| format!("decoding frame {frame}"))?;
        for (v, b) in planes.iter_mut().zip(buf.as_chunks::<2>().0) {
            *v = u16::from_le_bytes(*b);
        }
        let map = Map {
            grid,
            points: source_map(&model, frame, &p.views[frame], p.focals[frame], &grid),
        };
        let (y_in, rest) = planes.split_at(luma);
        let (cb_in, cr_in) = rest.split_at(chroma);
        let (y_out, rest_out) = out.split_at_mut(luma);
        let (cb_out, cr_out) = rest_out.split_at_mut(chroma);
        y_out
            .par_chunks_mut(w)
            .zip(cb_out.par_chunks_mut(cw))
            .zip(cr_out.par_chunks_mut(cw))
            .enumerate()
            .for_each(|(row, ((yo, cbo), cro))| {
                let oy = row as f64 + 0.5;
                for (x, v) in yo.iter_mut().enumerate() {
                    let q = map.at(x as f64 + 0.5, oy);
                    *v = sample(y_in, w, h, q.x - 0.5, q.y - 0.5);
                }
                for i in 0..cw {
                    // 4:2:2 chroma is co-sited with even luma columns
                    let q = map.at(2.0 * i as f64 + 0.5, oy);
                    let (cx, cy) = ((q.x - 0.5) / 2.0, q.y - 0.5);
                    cbo[i] = sample(cb_in, cw, h, cx, cy);
                    cro[i] = sample(cr_in, cw, h, cx, cy);
                }
            });
        for (b, v) in buf.as_chunks_mut::<2>().0.iter_mut().zip(&out) {
            *b = v.to_le_bytes();
        }
        output.write_all(&buf).context("encoding")?;
        if k % 100 == 0 {
            eprintln!(
                "frame {frame}: {:.1} fps",
                (k + 1) as f64 / started.elapsed().as_secs_f64()
            );
        }
    }
    drop(output);
    if !enc.wait()?.success() {
        bail!("ffmpeg encoder failed");
    }
    dec.wait()?;
    eprintln!("done: {} frames in {:.1?}", frames.len(), started.elapsed());
    Ok(())
}
