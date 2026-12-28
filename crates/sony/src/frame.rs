// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed per-frame records built from telemetry-parser's generic tag maps.
//!
//! Values stay in the units the camera records (raw IMU counts, nm, sensor
//! pixels); conversion into the camera model happens in `stabilis-core`.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use telemetry_parser::tags_impl::{
    GetWithType, GroupId, GroupedTagMap, TagDescription, TagId, TagMap, TagValue, TimeVector3,
    Vector3,
};
use telemetry_parser::{Input, InputOptions, TagFilter};

use crate::memory::{FreeMemory, Watch, free_memory};

/// Error of a file that is not a camera original (or not one we can read).
const NOT_AN_ORIGINAL: &str = "This file has no motion data from a Sony camera. Use the original file from the camera, \
     not a transcode, proxy or export.";

/// Gyroscope or accelerometer samples belonging to one frame, in raw counts.
#[derive(Debug, Clone, Serialize)]
pub struct ImuBlock {
    pub rate_hz: f64,
    /// Time of the first sample relative to the frame timestamp.
    pub offset_ms: f64,
    /// Raw counts per unit: deg/s or rad/s (gyro), g or m/s² (accelerometer).
    pub counts_per_unit: f64,
    /// True for rad/s (gyro) or m/s² (accelerometer).
    pub si_unit: bool,
    /// Axis mapping as recorded, e.g. "XYZ"; lowercase means an inverted axis.
    pub orientation: Option<String>,
    /// Zero-rate offset in raw counts, present only when the camera marks it valid.
    pub zero_offset: Option<[i16; 3]>,
    pub samples: Vec<[i16; 3]>,
}

impl ImuBlock {
    /// Samples converted to the recorded unit, with the zero-rate offset removed.
    pub fn scaled(&self) -> impl Iterator<Item = [f64; 3]> + '_ {
        let zero = self.zero_offset.unwrap_or([0; 3]);
        self.samples.iter().map(move |s| {
            std::array::from_fn(|i| (f64::from(s[i]) - f64::from(zero[i])) / self.counts_per_unit)
        })
    }
}

/// One entry of a timed 3-vector table (IBIS shift, IBIS roll, lens OSS).
/// `t` is in the table's own clock ticks; it restarts every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TimedXyz {
    pub t: i32,
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl From<&TimeVector3<i32>> for TimedXyz {
    fn from(v: &TimeVector3<i32>) -> Self {
        Self {
            t: v.t,
            x: v.x,
            y: v.y,
            z: v.z,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub enum Oss {
    Absent,
    /// The lens has OSS but does not report its position (single all −1 entry).
    NotReported,
    Samples(Vec<TimedXyz>),
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Imager {
    pub sensor_px: Option<(u32, u32)>,
    /// Pixel pitch in 1/`pitch_unit` metres.
    pub pixel_pitch: Option<(u32, u32)>,
    pub pitch_unit: Option<i32>,
    /// Capture window (the area of the sensor that was recorded), in sensor pixels.
    pub window_origin: Option<(f32, f32)>,
    pub window_size: Option<(f32, f32)>,
    pub first_frame_ts_ms: Option<f64>,
    pub exposure_ms: Option<f64>,
    pub readout_ms: Option<f64>,
    /// Clock of the IBIS tables, ticks per second.
    pub ibis_tick_rate: Option<i32>,
}

impl Imager {
    pub fn pixel_pitch_nm(&self) -> Option<f64> {
        let (px, _) = self.pixel_pitch?;
        let unit = f64::from(self.pitch_unit.unwrap_or(1_000_000_000));
        Some(f64::from(px) * 1e9 / unit)
    }
}

/// Per-frame lens curve (tag 0xe421): ray angles sampled over the image height.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LensCurve {
    pub focal_length_nm: u64,
    pub effective_sensor_height_nm: u64,
    pub coeff_scale: f64,
    pub coeffs: Vec<u16>,
}

/// In-camera 9×9 correction mesh (tag 0xe42f).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Mesh {
    pub enabled: Option<bool>,
    pub offset: (i32, i32),
    pub size: (u32, u32),
    /// Node offsets in 1/`divisions_2d` px, in the order the camera stores them.
    pub raw: Vec<(i16, i16)>,
    pub divisions_2d: (i32, i32),
    pub divisions: (u32, u32),
}

/// In-camera focal-plane (rolling-shutter band) table (tag 0xe423).
#[derive(Debug, Clone, Serialize)]
pub struct Bands {
    pub enabled: Option<bool>,
    pub unk1: i64,
    pub unk2: i64,
    pub scale: f64,
    pub values: Vec<(i16, i16)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SonyFrame {
    /// Container timestamp of the metadata sample, which matches the video frame.
    pub timestamp_ms: f64,
    pub duration_ms: f64,
    pub imager: Imager,
    pub gyro: Option<ImuBlock>,
    pub accel: Option<ImuBlock>,
    pub ibis_shift: Vec<TimedXyz>,
    pub ibis_roll: Vec<TimedXyz>,
    pub oss: Oss,
    /// Clock of the lens OSS table, ticks per second.
    pub oss_tick_rate: Option<i32>,
    pub focal_length_mm: Option<f32>,
    pub focus_distance_m: Option<f32>,
    /// In-camera distortion compensation (tag 0xe420).
    pub distortion_comp: Option<bool>,
    pub lens_curve: Option<LensCurve>,
    pub mesh: Option<Mesh>,
    pub bands: Option<Bands>,
    /// Capture frame rate recorded by the camera (differs from playback in S&Q).
    pub capture_fps: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SonyClip {
    pub camera_model: Option<String>,
    pub lens_model: Option<String>,
    pub has_breathing_profile: bool,
    /// Rotation flag of the video track in degrees (vertical video); players turn the picture by it.
    pub rotation_deg: i32,
    /// Frames whose metadata sample could not be decoded, filled in (see `fill_gaps`).
    pub filled_frames: usize,
    pub frames: Vec<SonyFrame>,
}

impl SonyClip {
    /// Whether every frame has a focal length, so that none has to be entered by hand.
    pub fn records_focal_length(&self) -> bool {
        self.frames.iter().all(|f| {
            f.focal_length_mm.is_some()
                || f.lens_curve.as_ref().is_some_and(|c| c.focal_length_nm > 0)
        })
    }
}

/// Why a clip's metadata could not be read. The texts are complete sentences:
/// the plugin draws them on the picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// The file is not there or the system cannot read it now (a drive that is not connected).
    File(String),
    /// The file will not do, however often it is read.
    Clip(String),
    /// The file is too long for the memory that is free; this much was left.
    Memory(FreeMemory),
}

impl ReadError {
    pub fn io(e: &io::Error) -> Self {
        /// Another program has opened the file and shares it with nobody.
        const SHARING_VIOLATION: i32 = 32;
        Self::File(match (e.kind(), e.raw_os_error()) {
            (io::ErrorKind::NotFound, _) => {
                "The source file cannot be found. Check that its drive is connected.".to_owned()
            }
            (_, Some(SHARING_VIOLATION)) if cfg!(windows) => {
                "The source file is in use by another program.".to_owned()
            }
            // Windows words its errors in the language of the system
            (kind, Some(code)) if cfg!(windows) => {
                format!("The source file cannot be read ({kind}, Windows error {code}).")
            }
            _ => format!("The source file cannot be read ({e})."),
        })
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(text) | Self::Clip(text) => f.write_str(text),
            Self::Memory(free) => {
                let gb = |bytes: u64| bytes as f64 / f64::from(1 << 30);
                write!(
                    f,
                    "There is not enough free memory to read the motion data of this clip \
                     ({:.1} GB of RAM, {:.1} GB with the {}). Close other programs, then Stabilis \
                     tries again.",
                    gb(free.ram),
                    gb(free.total),
                    if cfg!(windows) {
                        "page file"
                    } else {
                        "swap space"
                    }
                )
            }
        }
    }
}

impl std::error::Error for ReadError {}

/// Reads all real-time metadata of a Sony clip. Only the metadata track is
/// read; no video is decoded.
pub fn read_clip(path: &Path) -> Result<SonyClip, ReadError> {
    read_with(path, free_memory)
}

fn read_with(path: &Path, free: fn() -> Option<FreeMemory>) -> Result<SonyClip, ReadError> {
    let mut file = std::fs::File::open(path).map_err(|e| ReadError::io(&e))?;
    let len = file.metadata().map_err(|e| ReadError::io(&e))?.len();
    let size =
        usize::try_from(len).map_err(|_| ReadError::Clip("The file is too large.".to_owned()))?;
    let cancel = Arc::new(AtomicBool::new(false));
    let watch = Watch::default();
    if !watch.enough_to_start(len, free)
        && let Some(left) = watch.left.get()
    {
        return Err(ReadError::Memory(left));
    }
    let before_sample = |_| {
        if !watch.enough(free) {
            cancel.store(true, Ordering::Relaxed);
        }
    };
    let input = Input::from_stream_with_options(
        &mut file,
        size,
        path,
        before_sample,
        cancel.clone(),
        options(),
    );
    // A cancelled read succeeds, with the samples up to there
    if let Some(left) = watch.left.get() {
        return Err(ReadError::Memory(left));
    }
    let mut input = input.map_err(|_| ReadError::Clip(NOT_AN_ORIGINAL.to_owned()))?;
    if input.camera_type() != "Sony" {
        return Err(ReadError::Clip(format!(
            "This clip was recorded by a {} camera. Stabilis works only with clips from Sony cameras.",
            input.camera_type()
        )));
    }
    // Taken by value, so that every sample's tags are freed as soon as it is converted
    let Some(samples) = input.samples.take() else {
        return Err(ReadError::Clip(
            "The motion data of this clip cannot be read. The file may be damaged.".to_owned(),
        ));
    };
    let rotation_deg = samples.iter().find_map(|s| s.video_rotation).unwrap_or(0);

    let mut lens_model = None;
    let mut has_breathing_profile = false;
    let mut frames = Vec::with_capacity(samples.len());
    for sample in samples {
        let Some(mut map) = sample.tag_map else {
            continue;
        };
        for tags in map.values_mut() {
            tags.retain(|_, tag| !has_impossible_count(tag));
        }
        let map = &map;
        if lens_model.is_none() {
            lens_model = get::<String>(map.get(&GroupId::Lens), TagId::DisplayName);
        }
        has_breathing_profile |=
            get::<serde_json::Value>(map.get(&GroupId::LensBreathing), TagId::Data).is_some();
        frames.push(frame_from_map(map, sample.timestamp_ms, sample.duration_ms));
    }
    if frames.is_empty() {
        return Err(ReadError::Clip(NOT_AN_ORIGINAL.to_owned()));
    }
    let (mut frames, filled_frames) = fill_gaps(frames);
    fill_fields(&mut frames);

    Ok(SonyClip {
        camera_model: input.camera_model().cloned(),
        lens_model,
        has_breathing_profile,
        rotation_deg: rotation_deg.rem_euclid(360),
        filled_frames,
        frames,
    })
}

/// telemetry-parser drops a metadata sample it cannot decode, which would make
/// every later metadata frame belong to the wrong video frame. Gaps between
/// decoded samples get copies of the previous frame without its motion data
/// (the gyro and IBIS series are interpolated across them), and so does a
/// missing start, since the metadata track starts with the picture at 0 ms.
/// Returns the frames and how many were filled in; a gap longer than 10 s is
/// left as it is.
fn fill_gaps(frames: Vec<SonyFrame>) -> (Vec<SonyFrame>, usize) {
    let mut durations: Vec<f64> = frames
        .iter()
        .map(|f| f.duration_ms)
        .filter(|&d| d > 0.0)
        .collect();
    durations.sort_by(f64::total_cmp);
    let Some(&step) = durations.get(durations.len() / 2) else {
        return (frames, 0);
    };
    let mut out: Vec<SonyFrame> = Vec::with_capacity(frames.len());
    let mut filled = 0;
    for frame in frames {
        let start = out.last().map_or(-step, |prev| prev.timestamp_ms);
        let gap = (frame.timestamp_ms - start) / step;
        if gap.round() >= 2.0 && gap * step <= 10_000.0 {
            let missing = gap.round() as usize - 1;
            let blank = SonyFrame {
                duration_ms: step,
                gyro: None,
                accel: None,
                ibis_shift: Vec::new(),
                ibis_roll: Vec::new(),
                oss: Oss::Absent,
                ..out.last().unwrap_or(&frame).clone()
            };
            for k in 1..=missing {
                out.push(SonyFrame {
                    timestamp_ms: start + k as f64 * step,
                    ..blank.clone()
                });
            }
            filled += missing;
        }
        out.push(frame);
    }
    (out, filled)
}

/// A field that a frame lacks but others have takes the value of the frame
/// before it (of the first one that has it, at the start). Every frame we have
/// seen is complete; one incomplete frame must not refuse or bend a clip.
fn fill_fields(frames: &mut [SonyFrame]) {
    fn carry<T: Clone>(frames: &mut [SonyFrame], field: impl Fn(&mut SonyFrame) -> &mut Option<T>) {
        let Some(first) = frames.iter_mut().position(|f| field(f).is_some()) else {
            return;
        };
        if first > 0 {
            let value = field(&mut frames[first]).clone();
            *field(&mut frames[0]) = value;
        }
        for n in 1..frames.len() {
            if field(&mut frames[n]).is_none() {
                let value = field(&mut frames[n - 1]).clone();
                *field(&mut frames[n]) = value;
            }
        }
    }
    carry(frames, |f| &mut f.imager.sensor_px);
    carry(frames, |f| &mut f.imager.pixel_pitch);
    carry(frames, |f| &mut f.imager.pitch_unit);
    carry(frames, |f| &mut f.imager.window_origin);
    carry(frames, |f| &mut f.imager.window_size);
    carry(frames, |f| &mut f.imager.first_frame_ts_ms);
    carry(frames, |f| &mut f.imager.exposure_ms);
    carry(frames, |f| &mut f.imager.readout_ms);
    carry(frames, |f| &mut f.focal_length_mm);
    carry(frames, |f| &mut f.distortion_comp);
    carry(frames, |f| &mut f.lens_curve);
    carry(frames, |f| &mut f.mesh);
    carry(frames, |f| &mut f.bands);
}

/// Only the tags `frame_from_map` reads. telemetry-parser keeps every tag of
/// every frame in memory: with all of them, reading a 31-minute clip peaked at
/// 16 GB (in the plugin, inside Resolve's process), most of it lens-breathing
/// and default-group tags we never use (one of each is needed); now about 4 GB.
/// Leaving out single tags of the other groups saves nothing: a group takes at
/// least 6.5 KB per frame, room for 11 tags. `memory.rs` guards the rest.
fn options() -> InputOptions {
    let groups = [
        GroupId::Imager,
        GroupId::Gyroscope,
        GroupId::Accelerometer,
        GroupId::IBIS,
        GroupId::Lens,
        GroupId::LensOSS,
        GroupId::Custom("LensDistortion".into()),
        GroupId::Custom("MeshCorrection".into()),
        GroupId::Custom("FocalPlaneDistortion".into()),
    ];
    let tags = [
        (GroupId::Default, TagId::FrameRate),
        (GroupId::LensBreathing, TagId::Data),
    ];
    InputOptions {
        tag_whitelist: groups
            .into_iter()
            .map(TagFilter::EntireGroup)
            .chain(tags.into_iter().map(|(g, t)| TagFilter::SpecificTag(g, t)))
            .collect(),
        // Only the clip itself counts, not a .csv or .gcsv that lies next to it
        dont_look_for_sidecar_files: true,
        ..InputOptions::default()
    }
}

/// Whether a table claims more entries than its tag has bytes (a damaged file). telemetry-parser
/// decodes a tag when its value is first asked for, and gets the memory for all entries before it
/// reads one: up to 34 GB for one wrong byte. macOS grants that, because the memory is never used;
/// elsewhere it can fail, which ends the whole program.
fn has_impossible_count(tag: &TagDescription) -> bool {
    let (data, at) = match (&tag.value, tag.native_id) {
        (TagValue::Vec_TimeVector3_i32(v), _) => (&v.raw_data, 0),
        (TagValue::Vec_Vector3_i16(v), _) => (&v.raw_data, 0),
        (TagValue::Json(v), Some(0xe421)) => (&v.raw_data, 13),
        (TagValue::Json(v), Some(0xe423)) => (&v.raw_data, 8),
        _ => return false,
    };
    let Some(&[a, b, c, d]) = data.get(at..at + 4) else {
        return false;
    };
    let count = u32::from_be_bytes([a, b, c, d]);
    // -1 means that there is no table; for the bands telemetry-parser does not know that
    let none = count == u32::MAX && tag.native_id != Some(0xe423);
    count as usize > data.len() && !none
}

fn get<T: Clone>(map: Option<&TagMap>, id: TagId) -> Option<T>
where
    TagMap: GetWithType<T>,
{
    map.and_then(|m| m.get_t(id)).cloned()
}

fn custom<'a>(map: &'a GroupedTagMap, name: &'static str) -> Option<&'a TagMap> {
    map.get(&GroupId::Custom(name.into()))
}

fn json<T: for<'de> Deserialize<'de>>(map: Option<&TagMap>) -> Option<T> {
    serde_json::from_value(get::<serde_json::Value>(map, TagId::Data)?).ok()
}

fn timed_table(map: Option<&TagMap>, id: TagId) -> Option<Vec<TimedXyz>> {
    get::<Vec<TimeVector3<i32>>>(map, id).map(|v| v.iter().map(TimedXyz::from).collect())
}

fn imu(
    map: Option<&TagMap>,
    unit_tag: u32,
    time_unit_tag: u32,
    zero_tag: u32,
    zero_info_tag: u32,
) -> Option<ImuBlock> {
    let samples = get::<Vec<Vector3<i16>>>(map, TagId::Data)?;
    let mut offset_ms = get::<f64>(map, TagId::TimeOffset).unwrap_or(0.0);
    // telemetry-parser converts the offset assuming microseconds.
    if let Some(ticks) =
        get::<i32>(map, TagId::Unknown(time_unit_tag)).filter(|&t| t > 0 && t != 1_000_000)
    {
        offset_ms *= 1e6 / f64::from(ticks);
    }
    let zero_valid =
        get::<u16>(map, TagId::Unknown(zero_info_tag)).is_some_and(|info| info & 0x8000 != 0);
    let zero_offset = zero_valid
        .then(|| get::<Vector3<i16>>(map, TagId::Unknown(zero_tag)))
        .flatten()
        .map(|v| [v.x, v.y, v.z]);
    Some(ImuBlock {
        rate_hz: f64::from(get::<i32>(map, TagId::Frequency)?),
        offset_ms,
        counts_per_unit: f64::from(get::<f32>(map, TagId::Scale)?),
        si_unit: get::<bool>(map, TagId::Unknown(unit_tag)).unwrap_or(false),
        orientation: get::<String>(map, TagId::Orientation),
        zero_offset,
        samples: samples.iter().map(|v| [v.x, v.y, v.z]).collect(),
    })
}

#[derive(Deserialize)]
struct MeshJson {
    offset: (i32, i32),
    size: (u32, u32),
    raw_mesh: Vec<(i16, i16)>,
    divisions_2d: (i32, i32),
    divisions: (u32, u32),
}

#[derive(Deserialize)]
struct BandsJson {
    unk1: i64,
    unk2: i64,
    scale: f64,
    unk4: Vec<(i16, i16)>,
}

fn frame_from_map(map: &GroupedTagMap, timestamp_ms: f64, duration_ms: f64) -> SonyFrame {
    let im = map.get(&GroupId::Imager);
    let ibis = map.get(&GroupId::IBIS);
    let lens = map.get(&GroupId::Lens);
    let distortion = custom(map, "LensDistortion");
    let mesh = custom(map, "MeshCorrection");
    let bands = custom(map, "FocalPlaneDistortion");

    let oss_not_reported = TimedXyz {
        t: -1,
        x: -1,
        y: -1,
        z: -1,
    };
    let oss = match timed_table(map.get(&GroupId::LensOSS), TagId::Data) {
        None => Oss::Absent,
        Some(v) if v.is_empty() => Oss::Absent,
        Some(v) if v == [oss_not_reported] => Oss::NotReported,
        Some(v) => Oss::Samples(v),
    };

    SonyFrame {
        timestamp_ms,
        duration_ms,
        imager: Imager {
            sensor_px: get(im, TagId::SensorSizePixels),
            pixel_pitch: get(im, TagId::PixelPitch),
            pitch_unit: get(im, TagId::Unknown(0xe406)),
            window_origin: get(im, TagId::CaptureAreaOrigin),
            window_size: get(im, TagId::CaptureAreaSize),
            first_frame_ts_ms: get(im, TagId::FirstFrameTimestamp),
            exposure_ms: get(im, TagId::ExposureTime),
            readout_ms: get(im, TagId::FrameReadoutTime),
            ibis_tick_rate: get(im, TagId::Unknown(0xe40b)),
        },
        gyro: imu(map.get(&GroupId::Gyroscope), 0xe438, 0xe436, 0xe43d, 0xe43e),
        accel: imu(
            map.get(&GroupId::Accelerometer),
            0xe448,
            0xe446,
            0xe44d,
            0xe44e,
        ),
        ibis_shift: timed_table(ibis, TagId::Data).unwrap_or_default(),
        ibis_roll: timed_table(ibis, TagId::Data2).unwrap_or_default(),
        oss,
        oss_tick_rate: get(map.get(&GroupId::LensOSS), TagId::Unknown(0xe415)),
        // 0 and values that are not numbers mean that the lens reports none
        focal_length_mm: get(lens, TagId::FocalLength).filter(|mm: &f32| *mm > 0.0),
        focus_distance_m: get(lens, TagId::FocusDistance),
        distortion_comp: get(distortion, TagId::Enabled),
        lens_curve: json(distortion),
        mesh: json::<MeshJson>(mesh).map(|m| Mesh {
            enabled: get(mesh, TagId::Enabled),
            offset: m.offset,
            size: m.size,
            raw: m.raw_mesh,
            divisions_2d: m.divisions_2d,
            divisions: m.divisions,
        }),
        bands: json::<BandsJson>(bands).map(|b| Bands {
            enabled: get(bands, TagId::Enabled),
            unk1: b.unk1,
            unk2: b.unk2,
            scale: b.scale,
            values: b.unk4,
        }),
        capture_fps: get(map.get(&GroupId::Default), TagId::FrameRate),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_clip;

    fn frame(timestamp_ms: f64) -> SonyFrame {
        SonyFrame {
            timestamp_ms,
            duration_ms: 40.0,
            imager: Imager::default(),
            gyro: Some(ImuBlock {
                rate_hz: 2000.0,
                offset_ms: 0.0,
                counts_per_unit: 1.0,
                si_unit: false,
                orientation: None,
                zero_offset: None,
                samples: vec![[1, 2, 3]],
            }),
            accel: None,
            ibis_shift: vec![TimedXyz {
                t: 0,
                x: 1,
                y: 2,
                z: 0,
            }],
            ibis_roll: Vec::new(),
            oss: Oss::Absent,
            oss_tick_rate: None,
            focal_length_mm: Some(24.0),
            focus_distance_m: None,
            distortion_comp: Some(true),
            lens_curve: None,
            mesh: None,
            bands: None,
            capture_fps: Some(25.0),
        }
    }

    #[test]
    fn dropped_samples_are_filled_in_so_frames_stay_aligned() {
        let times = [0.0, 40.0, 160.0, 200.0];
        let (frames, filled) = fill_gaps(times.iter().map(|&t| frame(t)).collect());
        assert_eq!(filled, 2);
        let got: Vec<f64> = frames.iter().map(|f| f.timestamp_ms).collect();
        assert_eq!(got, [0.0, 40.0, 80.0, 120.0, 160.0, 200.0]);
        assert!(frames[2].gyro.is_none() && frames[2].ibis_shift.is_empty());
        assert_eq!(frames[2].focal_length_mm, Some(24.0));
        assert!(frames[4].gyro.is_some());
    }

    #[test]
    fn a_missing_start_is_filled_in_too() {
        let (frames, filled) = fill_gaps(vec![frame(80.0), frame(120.0)]);
        assert_eq!(filled, 2);
        let got: Vec<f64> = frames.iter().map(|f| f.timestamp_ms).collect();
        assert_eq!(got, [0.0, 40.0, 80.0, 120.0]);
        assert!(frames[0].gyro.is_none() && frames[2].gyro.is_some());
    }

    #[test]
    fn fields_missing_in_single_frames_come_from_their_neighbours() {
        let mut frames: Vec<_> = (0..4).map(|n| frame(f64::from(n) * 40.0)).collect();
        for (n, f) in frames.iter_mut().enumerate() {
            f.focal_length_mm = [None, Some(24.0), None, Some(35.0)][n];
        }
        fill_fields(&mut frames);
        let got: Vec<_> = frames.iter().map(|f| f.focal_length_mm).collect();
        assert_eq!(got, [Some(24.0), Some(24.0), Some(24.0), Some(35.0)]);
        assert!(frames.iter().all(|f| f.lens_curve.is_none()));
    }

    #[test]
    fn a_missing_file_and_a_file_without_metadata_are_told_apart() {
        let missing = read_clip(Path::new("/nonexistent/clip.mp4")).unwrap_err();
        assert!(matches!(missing, ReadError::File(_)), "{missing}");
        let other = read_clip(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/Cargo.toml"
        )));
        assert_eq!(
            other.unwrap_err(),
            ReadError::Clip(NOT_AN_ORIGINAL.to_owned())
        );
    }

    #[test]
    fn reading_stops_when_memory_runs_short() {
        const GB: u64 = 1 << 30;
        let sample = test_clip::sample([0; 3], 0);
        let path = std::env::temp_dir().join(format!("stabilis-memory-{}.mp4", std::process::id()));
        std::fs::write(&path, test_clip::file(&vec![sample; 2000])).unwrap();
        let enough = || {
            Some(FreeMemory {
                ram: 2 * GB,
                total: 2 * GB,
            })
        };
        const LEFT: FreeMemory = FreeMemory {
            ram: GB / 4,
            total: GB / 2,
        };
        assert_eq!(read_with(&path, enough).unwrap().frames.len(), 2000);
        let error = read_with(&path, || Some(LEFT)).unwrap_err();
        assert_eq!(error, ReadError::Memory(LEFT));
        let text = error.to_string();
        assert!(text.contains("(0.2 GB of RAM, 0.5 GB with"), "{text}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_file_that_another_program_has_open_can_be_read() {
        let path =
            std::env::temp_dir().join(format!("stabilis-żółw-映像-{}.mp4", std::process::id()));
        std::fs::write(&path, "not a clip").unwrap();
        let read = || read_clip(&path).unwrap_err();
        let writer = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        assert_eq!(read(), ReadError::Clip(NOT_AN_ORIGINAL.to_owned()));
        drop(writer);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            // FILE_SHARE_READ, as a program that plays the file opens it
            let player = options.read(true).share_mode(1).open(&path).unwrap();
            assert_eq!(read(), ReadError::Clip(NOT_AN_ORIGINAL.to_owned()));
            drop(player);
            let alone = options.share_mode(0).open(&path).unwrap();
            let text = "The source file is in use by another program.";
            assert_eq!(read(), ReadError::File(text.to_owned()));
            drop(alone);
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn regular_and_broken_timelines_are_left_alone() {
        let regular: Vec<_> = (0..5).map(|n| frame(f64::from(n) * 40.0)).collect();
        assert_eq!(fill_gaps(regular).1, 0);
        // a jitter of a few ms or a gap longer than 10 s is not a dropped sample
        let odd = vec![frame(0.0), frame(55.0), frame(20_055.0)];
        let (frames, filled) = fill_gaps(odd);
        assert_eq!((frames.len(), filled), (3, 0));
    }
}
