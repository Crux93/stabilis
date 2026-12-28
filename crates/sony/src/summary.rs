// SPDX-License-Identifier: GPL-3.0-or-later
//! Clip-level summary of the recorded metadata and SteadyShot mode inference.

use serde::Serialize;

use crate::{ImuBlock, Oss, SonyClip, SonyFrame};

/// In-camera stabilization mode, inferred from what the metadata shows.
///
/// The camera does not record the menu setting directly, so this is a
/// heuristic: a moving capture window means Dynamic Active, a fixed window
/// with a ~1.1× crop means Active, a moving IBIS sensor without a crop means
/// Standard, and a still sensor means Off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SteadyShotMode {
    Off,
    Standard,
    Active,
    DynamicActive,
    Unknown,
}

impl SteadyShotMode {
    /// Frequency above which pitch and yaw are left as recorded (see
    /// `PathParams::keep_above_hz`). In Dynamic Active the picture lacks most
    /// of the fast motion the metadata predicts. In Standard (ZV-E1) and Active
    /// (A7S III) the model predicts the picture's motion up to 12.5 Hz, so
    /// everything is stabilized (docs/how-it-works.md).
    pub fn keep_above_hz(self) -> Option<f64> {
        match self {
            Self::DynamicActive => Some(4.0),
            Self::Off | Self::Standard | Self::Active | Self::Unknown => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Standard => "Standard",
            Self::Active => "Active",
            Self::DynamicActive => "Dynamic Active",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Range<T> {
    pub min: T,
    pub max: T,
}

fn range<T: PartialOrd + Copy>(values: impl IntoIterator<Item = T>) -> Option<Range<T>> {
    values.into_iter().fold(None, |acc, v| match acc {
        None => Some(Range { min: v, max: v }),
        Some(r) => Some(Range {
            min: if v < r.min { v } else { r.min },
            max: if v > r.max { v } else { r.max },
        }),
    })
}

/// Peak-to-peak spread of 2-D values, per axis.
fn spread2(values: impl IntoIterator<Item = (f64, f64)>) -> Option<(f64, f64)> {
    let (xs, ys): (Vec<f64>, Vec<f64>) = values.into_iter().unzip();
    let x = range(xs)?;
    let y = range(ys)?;
    Some((x.max - x.min, y.max - y.min))
}

#[derive(Debug, Clone, Serialize)]
pub struct ImuSummary {
    pub rate_hz: f64,
    pub per_frame: Range<usize>,
    pub orientation: Option<String>,
    pub si_unit: bool,
    pub zero_offset_valid: bool,
    pub offset_ms: Range<f64>,
    /// Largest sample magnitude: deg/s for the gyro, the recorded unit for the accelerometer.
    pub peak: f64,
}

fn imu_summary<'a>(
    blocks: impl Iterator<Item = &'a ImuBlock> + Clone,
    to_degrees: bool,
) -> Option<ImuSummary> {
    let first = blocks.clone().next()?;
    let peak = blocks
        .clone()
        .flat_map(|b| {
            b.scaled().map(move |v| {
                let n = v.iter().map(|c| c * c).sum::<f64>().sqrt();
                if to_degrees && b.si_unit {
                    n.to_degrees()
                } else {
                    n
                }
            })
        })
        .fold(0.0, f64::max);
    Some(ImuSummary {
        rate_hz: first.rate_hz,
        per_frame: range(blocks.clone().map(|b| b.samples.len()))?,
        orientation: first.orientation.clone(),
        si_unit: first.si_unit,
        zero_offset_valid: first.zero_offset.is_some(),
        offset_ms: range(blocks.map(|b| b.offset_ms))?,
        peak,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum OssStatus {
    /// No lens OSS table at all.
    Absent,
    /// The lens has OSS but does not report its position.
    NotReported,
    /// The table is present but never moves (lens without OSS, or OSS off).
    Static,
    Moving,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipSummary {
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub frames: usize,
    /// Playback frame rate, from the container timestamps.
    pub fps: Option<f64>,
    /// Capture frame rate recorded by the camera.
    pub capture_fps: Option<f64>,
    pub gyro: Option<ImuSummary>,
    pub accel: Option<ImuSummary>,
    pub sensor_px: Option<(u32, u32)>,
    pub pixel_pitch_nm: Option<f64>,
    pub window_size: Option<(f32, f32)>,
    /// Sensor width divided by capture-window width.
    pub window_crop: Option<f64>,
    /// Peak-to-peak movement of the capture window's centre, in sensor pixels.
    /// (Its corner also moves when the window changes size: digital zoom,
    /// breathing compensation.)
    pub window_motion_px: Option<(f64, f64)>,
    pub exposure_ms: Option<Range<f64>>,
    pub readout_ms: Option<Range<f64>>,
    pub ibis_per_frame: Option<Range<usize>>,
    /// Peak-to-peak IBIS sensor shift, converted to sensor pixels.
    pub ibis_motion_px: Option<(f64, f64)>,
    pub ibis_roll_present: bool,
    pub oss: OssStatus,
    pub distortion_comp: Option<bool>,
    pub focal_length_mm: Option<Range<f32>>,
    /// Focal length stored with the lens curve (more precise than the lens tag).
    pub curve_focal_length_mm: Option<Range<f64>>,
    /// Largest correction-mesh node offset, in raw mesh units.
    pub mesh_max_abs: Option<i32>,
    pub mesh_varies: bool,
    pub bands_active: bool,
    pub has_breathing_profile: bool,
    pub mode: SteadyShotMode,
    pub notes: Vec<String>,
}

fn playback_fps(frames: &[SonyFrame]) -> Option<f64> {
    let mut durations: Vec<f64> = frames
        .iter()
        .map(|f| f.duration_ms)
        .filter(|&d| d > 0.0)
        .collect();
    durations.sort_by(f64::total_cmp);
    let median = *durations.get(durations.len() / 2)?;
    Some(1000.0 / median)
}

pub fn summarize(clip: &SonyClip) -> ClipSummary {
    let frames = &clip.frames;
    let fps = playback_fps(frames);
    let capture_fps = frames.iter().find_map(|f| f.capture_fps);
    let gyro = imu_summary(frames.iter().filter_map(|f| f.gyro.as_ref()), true);
    let accel = imu_summary(frames.iter().filter_map(|f| f.accel.as_ref()), false);

    let sensor_px = frames.iter().find_map(|f| f.imager.sensor_px);
    let pixel_pitch_nm = frames.iter().find_map(|f| f.imager.pixel_pitch_nm());
    let window_size = frames.iter().find_map(|f| f.imager.window_size);
    let window_crop = sensor_px
        .zip(window_size)
        .map(|(s, w)| f64::from(s.0) / f64::from(w.0));
    let window_motion_px = spread2(
        frames
            .iter()
            .filter_map(|f| f.imager.window_origin.zip(f.imager.window_size))
            .map(|((x, y), (w, h))| {
                (
                    f64::from(x) + f64::from(w) / 2.0,
                    f64::from(y) + f64::from(h) / 2.0,
                )
            }),
    );

    let ibis_motion_px = pixel_pitch_nm.and_then(|pitch| {
        spread2(
            frames
                .iter()
                .flat_map(|f| &f.ibis_shift)
                .map(|s| (f64::from(s.x) / pitch, f64::from(s.y) / pitch)),
        )
    });

    let oss_samples: Vec<_> = frames
        .iter()
        .filter_map(|f| match &f.oss {
            Oss::Samples(s) => Some(s),
            _ => None,
        })
        .flatten()
        .collect();
    let oss_motion = spread2(oss_samples.iter().map(|s| (f64::from(s.x), f64::from(s.y))));
    let oss = if let Some((x, y)) = oss_motion {
        if x > 0.0 || y > 0.0 {
            OssStatus::Moving
        } else {
            OssStatus::Static
        }
    } else if frames.iter().any(|f| matches!(f.oss, Oss::NotReported)) {
        OssStatus::NotReported
    } else {
        OssStatus::Absent
    };

    let meshes: Vec<_> = frames.iter().filter_map(|f| f.mesh.as_ref()).collect();
    let mesh_max_abs = meshes
        .iter()
        .flat_map(|m| &m.raw)
        .map(|&(x, y)| i32::from(x).abs().max(i32::from(y).abs()))
        .max();
    let mesh_varies = meshes.windows(2).any(|w| w[0].raw != w[1].raw);
    let bands_active = frames
        .iter()
        .filter_map(|f| f.bands.as_ref())
        .any(|b| b.values.iter().any(|&v| v != (0, 0)));

    let moving = |m: Option<(f64, f64)>| m.is_some_and(|(x, y)| x.max(y) > 2.0);
    let mode = if gyro.is_none() {
        SteadyShotMode::Unknown
    } else if moving(window_motion_px) {
        SteadyShotMode::DynamicActive
    } else if window_crop.is_some_and(|c| (1.05..1.35).contains(&c)) {
        SteadyShotMode::Active
    } else if moving(ibis_motion_px) {
        SteadyShotMode::Standard
    } else {
        SteadyShotMode::Off
    };

    let mut notes = Vec::new();
    if gyro.is_none() {
        notes.push("no gyroscope data: this clip cannot be stabilized from metadata".to_owned());
    }
    if clip.filled_frames > 0 {
        notes.push(format!(
            "{} metadata frame(s) could not be decoded; filled in without motion data",
            clip.filled_frames
        ));
    }
    if let (Some(capture), Some(playback)) = (capture_fps, fps)
        && (capture - playback).abs() > 0.5
    {
        notes.push(format!(
            "S&Q clip: captured at {capture:.2} fps, plays at {playback:.2} fps"
        ));
    }
    if mode != SteadyShotMode::DynamicActive && window_crop.is_some_and(|c| c >= 1.35) {
        notes
            .push("capture window crop of 1.35× or more suggests APS-C / Super 35 mode".to_owned());
    }
    if gyro.is_some() && !clip.records_focal_length() {
        notes.push(
            "the lens records no focal length (no electronic contacts?): \
             it has to be entered by hand"
                .to_owned(),
        );
    }
    if oss == OssStatus::NotReported {
        notes.push("lens has OSS but does not report its position: shoot with OSS off".to_owned());
    }
    if clip.rotation_deg != 0 {
        notes.push(format!(
            "the picture is marked as rotated by {}°: such clips are not supported",
            clip.rotation_deg
        ));
    }

    ClipSummary {
        camera_model: clip.camera_model.clone(),
        lens_model: clip.lens_model.clone(),
        frames: frames.len(),
        fps,
        capture_fps,
        gyro,
        accel,
        sensor_px,
        pixel_pitch_nm,
        window_size,
        window_crop,
        window_motion_px,
        exposure_ms: range(frames.iter().filter_map(|f| f.imager.exposure_ms)),
        readout_ms: range(frames.iter().filter_map(|f| f.imager.readout_ms)),
        ibis_per_frame: range(
            frames
                .iter()
                .filter(|f| !f.ibis_shift.is_empty())
                .map(|f| f.ibis_shift.len()),
        ),
        ibis_motion_px,
        ibis_roll_present: frames.iter().any(|f| !f.ibis_roll.is_empty()),
        oss,
        distortion_comp: frames.iter().find_map(|f| f.distortion_comp),
        focal_length_mm: range(frames.iter().filter_map(|f| f.focal_length_mm)),
        curve_focal_length_mm: range(
            frames
                .iter()
                .filter_map(|f| f.lens_curve.as_ref())
                .map(|c| c.focal_length_nm as f64 / 1e6),
        ),
        mesh_max_abs,
        mesh_varies,
        bands_active,
        has_breathing_profile: clip.has_breathing_profile,
        mode,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_spread() {
        assert_eq!(range([3, 1, 2]), Some(Range { min: 1, max: 3 }));
        assert_eq!(range(Vec::<i32>::new()), None);
        assert_eq!(spread2([(0.0, 5.0), (4.0, 1.0)]), Some((4.0, 4.0)));
    }

    #[test]
    fn only_dynamic_active_keeps_fast_motion() {
        // Measured on ZV-E1 Dynamic Active and Standard and A7S III Active
        assert_eq!(SteadyShotMode::DynamicActive.keep_above_hz(), Some(4.0));
        for mode in [
            SteadyShotMode::Off,
            SteadyShotMode::Standard,
            SteadyShotMode::Active,
            SteadyShotMode::Unknown,
        ] {
            assert_eq!(mode.keep_above_hz(), None, "{mode:?}");
        }
    }
}
