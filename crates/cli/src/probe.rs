// SPDX-License-Identifier: GPL-3.0-or-later
//! `stabilis probe`: what motion metadata a clip carries, and how it was shot.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use stabilis_sony::{ClipSummary, Range, SonyClip};

#[derive(clap::Args)]
pub struct Args {
    /// Clips to read. Only the metadata track is read; no video is decoded.
    #[arg(required = true)]
    files: Vec<PathBuf>,
    /// One line per clip.
    #[arg(long)]
    brief: bool,
    /// Print the summaries as JSON.
    #[arg(long, conflicts_with = "brief")]
    json: bool,
    /// Also write per-frame CSV files (frames, gyro, accel, IBIS) into this directory.
    #[arg(long)]
    csv_dir: Option<PathBuf>,
    /// Also write every decoded frame record (all tags, raw units) as `<clip>.json` into this directory.
    #[arg(long)]
    dump_dir: Option<PathBuf>,
}

pub fn run(args: Args) -> Result<()> {
    let mut failed = 0;
    let mut json = Vec::new();
    for path in &args.files {
        let clip = match stabilis_sony::read_clip(path) {
            Ok(clip) => clip,
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                failed += 1;
                continue;
            }
        };
        let summary = stabilis_sony::summarize(&clip);
        if let Some(dir) = &args.csv_dir {
            write_csv(dir, path, &clip)
                .with_context(|| format!("writing CSV for {}", path.display()))?;
        }
        if let Some(dir) = &args.dump_dir {
            write_dump(dir, path, &clip)
                .with_context(|| format!("writing dump for {}", path.display()))?;
        }
        if args.json {
            json.push(serde_json::json!({ "file": path, "summary": summary }));
        } else if args.brief {
            print_brief(path, &summary);
        } else {
            print_full(path, &summary);
        }
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&json)?);
    }
    if failed > 0 {
        bail!("{failed} of {} clips could not be read", args.files.len());
    }
    Ok(())
}

fn write_dump(dir: &Path, path: &Path, clip: &SonyClip) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let stem = path
        .file_stem()
        .map_or_else(|| "clip".into(), |s| s.to_string_lossy().into_owned());
    let mut out = BufWriter::new(File::create(dir.join(format!("{stem}.json")))?);
    serde_json::to_writer(&mut out, clip)?;
    out.flush()?;
    Ok(())
}

fn name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn span<T: std::fmt::Display + PartialEq>(r: &Option<Range<T>>, unit: &str) -> String {
    match r {
        None => "-".to_owned(),
        Some(r) if r.min == r.max => format!("{}{unit}", r.min),
        Some(r) => format!("{}–{}{unit}", r.min, r.max),
    }
}

fn span_f(r: &Option<Range<f64>>, decimals: usize, unit: &str) -> String {
    match r {
        None => "-".to_owned(),
        Some(r) if (r.max - r.min).abs() < 10f64.powi(-(decimals as i32)) => {
            format!("{:.*}{unit}", decimals, r.min)
        }
        Some(r) => format!("{:.*}–{:.*}{unit}", decimals, r.min, decimals, r.max),
    }
}

fn print_full(path: &Path, s: &ClipSummary) {
    let or = |v: &Option<String>| v.clone().unwrap_or_else(|| "?".to_owned());
    println!("{}", name(path));
    println!(
        "  camera    {} | {}",
        or(&s.camera_model),
        or(&s.lens_model)
    );
    println!(
        "  frames    {} @ {} fps (capture {})",
        s.frames,
        s.fps.map_or("?".into(), |f| format!("{f:.3}")),
        s.capture_fps.map_or("?".into(), |f| format!("{f:.2}"))
    );
    println!("  mode      {} (inferred from metadata)", s.mode.label());
    if let (Some(w), Some(px)) = (s.window_size, s.sensor_px) {
        let motion = s
            .window_motion_px
            .map_or(String::new(), |(x, y)| format!(", moves {x:.1}×{y:.1} px"));
        println!(
            "  window    {:.0}×{:.0} of {}×{} px (crop {:.3}×){motion}",
            w.0,
            w.1,
            px.0,
            px.1,
            s.window_crop.unwrap_or(f64::NAN)
        );
    }
    println!(
        "  timing    exposure {}, readout {}, pixel pitch {}",
        span_f(&s.exposure_ms, 2, " ms"),
        span_f(&s.readout_ms, 2, " ms"),
        s.pixel_pitch_nm
            .map_or("?".into(), |p| format!("{:.3} µm", p / 1000.0))
    );
    for (label, imu, unit) in [("gyro", &s.gyro, "°/s"), ("accel", &s.accel, "")] {
        match imu {
            None => println!("  {label:<9} none"),
            Some(i) => println!(
                "  {label:<9} {:.0} Hz, {}/frame, axes {}, zero offset {}, first sample at {}, peak {:.1}{unit}",
                i.rate_hz,
                span(&Some(i.per_frame), ""),
                i.orientation.as_deref().unwrap_or("?"),
                if i.zero_offset_valid {
                    "valid"
                } else {
                    "not valid"
                },
                span_f(&Some(i.offset_ms), 3, " ms"),
                i.peak
            ),
        }
    }
    match (&s.ibis_per_frame, s.ibis_motion_px) {
        (None, _) => println!("  ibis      none"),
        (per_frame, motion) => println!(
            "  ibis      {}/frame, moves {}, roll {}",
            span(per_frame, ""),
            motion.map_or("?".into(), |(x, y)| format!("{x:.1}×{y:.1} px")),
            if s.ibis_roll_present { "yes" } else { "no" }
        ),
    }
    println!("  oss       {:?}", s.oss);
    println!(
        "  lens      distortion comp {}, focal {}, curve focal {}",
        s.distortion_comp
            .map_or("?", |d| if d { "on" } else { "off" }),
        span(&s.focal_length_mm, " mm"),
        span_f(&s.curve_focal_length_mm, 2, " mm")
    );
    println!(
        "  mesh      {}",
        s.mesh_max_abs.map_or("none".into(), |m| format!(
            "max {m}, {}",
            if s.mesh_varies { "varies" } else { "constant" }
        ))
    );
    println!(
        "  bands     {}",
        if s.bands_active { "active" } else { "inactive" }
    );
    println!(
        "  breathing {}",
        if s.has_breathing_profile {
            "profile present"
        } else {
            "no profile"
        }
    );
    for note in &s.notes {
        println!("  note      {note}");
    }
    println!();
}

fn print_brief(path: &Path, s: &ClipSummary) {
    println!(
        "{:<30} {:<10} {:<34} {:>6} {:>7} {:<15} crop {:<6} gyro {:<6} ibis {:<14} dc {:<3} {}",
        name(path),
        s.camera_model.as_deref().unwrap_or("?"),
        s.lens_model.as_deref().unwrap_or("?"),
        s.frames,
        s.fps.map_or("?".into(), |f| format!("{f:.2}")),
        s.mode.label(),
        s.window_crop.map_or("?".into(), |c| format!("{c:.3}")),
        s.gyro
            .as_ref()
            .map_or("-".into(), |g| format!("{:.0}", g.rate_hz)),
        s.ibis_motion_px
            .map_or("-".into(), |(x, y)| format!("{x:.0}×{y:.0}px")),
        s.distortion_comp
            .map_or("?", |d| if d { "on" } else { "off" }),
        s.notes.join("; ")
    );
}

fn write_csv(dir: &Path, path: &Path, clip: &SonyClip) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let stem = path
        .file_stem()
        .map_or_else(|| "clip".into(), |s| s.to_string_lossy().into_owned());
    let create = |suffix: &str| -> Result<BufWriter<File>> {
        Ok(BufWriter::new(File::create(
            dir.join(format!("{stem}.{suffix}.csv")),
        )?))
    };

    let mut frames = create("frames")?;
    writeln!(
        frames,
        "frame,timestamp_ms,duration_ms,exposure_ms,readout_ms,first_frame_ts_ms,win_x,win_y,win_w,win_h,\
         focal_mm,curve_focal_mm,focus_m,distortion_comp,ibis_n,mesh_max_abs,bands_max_abs"
    )?;
    let opt = |v: Option<f64>| v.map_or(String::new(), |v| v.to_string());
    for (n, f) in clip.frames.iter().enumerate() {
        let (wx, wy) = f.imager.window_origin.unzip();
        let (ww, wh) = f.imager.window_size.unzip();
        let mesh_max = f.mesh.as_ref().and_then(|m| {
            m.raw
                .iter()
                .map(|&(x, y)| x.unsigned_abs().max(y.unsigned_abs()))
                .max()
        });
        let bands_max = f.bands.as_ref().and_then(|b| {
            b.values
                .iter()
                .map(|&(x, y)| x.unsigned_abs().max(y.unsigned_abs()))
                .max()
        });
        writeln!(
            frames,
            "{n},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            f.timestamp_ms,
            f.duration_ms,
            opt(f.imager.exposure_ms),
            opt(f.imager.readout_ms),
            opt(f.imager.first_frame_ts_ms),
            opt(wx.map(f64::from)),
            opt(wy.map(f64::from)),
            opt(ww.map(f64::from)),
            opt(wh.map(f64::from)),
            opt(f.focal_length_mm.map(f64::from)),
            opt(f
                .lens_curve
                .as_ref()
                .map(|c| c.focal_length_nm as f64 / 1e6)),
            opt(f.focus_distance_m.map(f64::from)),
            f.distortion_comp
                .map_or(String::new(), |d| u8::from(d).to_string()),
            f.ibis_shift.len(),
            mesh_max.map_or(String::new(), |m| m.to_string()),
            bands_max.map_or(String::new(), |m| m.to_string()),
        )?;
    }

    for (suffix, pick, to_degrees) in [
        (
            "gyro",
            (|f| f.gyro.as_ref())
                as fn(&stabilis_sony::SonyFrame) -> Option<&stabilis_sony::ImuBlock>,
            true,
        ),
        ("accel", |f| f.accel.as_ref(), false),
    ] {
        let mut out = create(suffix)?;
        writeln!(out, "frame,i,t_ms,x,y,z")?;
        for (n, f) in clip.frames.iter().enumerate() {
            let Some(block) = pick(f) else { continue };
            for (i, v) in block.scaled().enumerate() {
                let t = f.timestamp_ms + block.offset_ms + i as f64 * 1000.0 / block.rate_hz;
                let v = if to_degrees && block.si_unit {
                    v.map(f64::to_degrees)
                } else {
                    v
                };
                writeln!(out, "{n},{i},{t},{},{},{}", v[0], v[1], v[2])?;
            }
        }
    }

    for (suffix, pick) in [
        (
            "ibis",
            (|f| &f.ibis_shift) as fn(&stabilis_sony::SonyFrame) -> &Vec<stabilis_sony::TimedXyz>,
        ),
        ("ibis_roll", |f| &f.ibis_roll),
    ] {
        let mut out = create(suffix)?;
        writeln!(out, "frame,i,t_raw,x,y,z")?;
        for (n, f) in clip.frames.iter().enumerate() {
            for (i, s) in pick(f).iter().enumerate() {
                writeln!(out, "{n},{i},{},{},{},{}", s.t, s.x, s.y, s.z)?;
            }
        }
    }
    Ok(())
}
