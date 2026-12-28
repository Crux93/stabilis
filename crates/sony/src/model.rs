// SPDX-License-Identifier: GPL-3.0-or-later
//! Sony camera model: recorded pixel ↔ world ray.
//!
//! Mapping of a world ray to a recorded pixel at the readout time `t` of its
//! sensor row:
//!
//! ```text
//! ray_cam = R(t)⁻¹ · ray_world
//! u       = lens(ray_cam)                    image point relative to the optical axis, sensor px
//! s       = C + Rot(−ρ(t)) · (u − d(t))      d = sensor shift (IBIS) − lens shift (OSS), nm / pitch;
//!                                            ρ = sensor roll, z / 1000 °
//! p       = mesh⁻¹(s)                        the camera's forward mesh maps recorded → physical
//! p_b     = p − bands(p_y)                   cumulative focal-plane shear
//! q       = (p_b − window_origin) · video / window_size
//! ```
//!
//! Derived from Gyroflow (<https://github.com/gyroflow/gyroflow>, GPL-3.0-or-later),
//! commit d918ab3: how the camera's tables are read and in which order they apply
//! follows `src/core/gyro_source/sony.rs`, `src/core/gyro_source/splines.rs`,
//! `src/core/stabilization/distortion_models/sony.rs`,
//! `src/core/stabilization/cpu_undistort.rs` and `src/core/gpu/wgpu_undistort.wgsl`.
//! Rewritten in Rust for this project and changed in 2026: inverse mapping in both
//! directions, per-body gyro calibration, handling of missing and implausible data.
//!
//! Copyright of the original files:
//! - `gyro_source/sony.rs`: Copyright © 2024 Adrian <adrian.eddy at gmail>, Vladimir Pinchuk
//! - `gyro_source/splines.rs`: Copyright © 2024 Vladimir Pinchuk (<https://github.com/VladimirP1>),
//!   Adrian <adrian.eddy at gmail>
//! - `distortion_models/sony.rs`: Copyright © 2024 Vladimir Pinchuk (<https://github.com/VladimirP1>)
//! - `cpu_undistort.rs`, `wgpu_undistort.wgsl`: Copyright © 2021-2022 Adrian <adrian.eddy at gmail>

use std::sync::Arc;

use nalgebra::{Matrix2, Matrix3, Rotation3, UnitQuaternion, Vector2, Vector3};
use stabilis_core::CameraModel;
use stabilis_core::math::{CardinalBasis, NaturalSpline, interp, slerp};

use crate::{Bands as BandsRecord, LensCurve, Mesh as MeshRecord, Oss, SonyClip, SonyFrame};

/// End of the lens curve's linear region near the axis (the knots are quantised to 1/200°).
const THETA0: f64 = 3.0 * std::f64::consts::PI / 180.0;

/// Error of a clip shot with a lens that reports nothing (manual lenses, adapters without electronics).
pub const NO_FOCAL_LENGTH: &str = "The lens did not report its focal length. \
     Enter the focal length marked on the lens under “Lens focal length (mm)”.";

/// Error of a clip without motion data. Some modes record none at all, not even the imager
/// group (A7S III in 4K 100p; S&Q), and some bodies never record any.
fn no_gyro(camera_model: Option<&str>) -> String {
    format!(
        "{} recorded no gyro data for this clip. Some cameras never record it, others leave it out \
         in some modes (slow motion S&Q, 4K 100p/120p). Resolve’s own stabilizer works without it: \
         Inspector > Stabilization.",
        camera_model.unwrap_or("The camera")
    )
}

/// Error of a clip that lacks what the camera model is built from.
fn incomplete(camera_model: Option<&str>, what: &str) -> String {
    format!(
        "The motion data of this clip is incomplete ({what} missing, {}). \
         Please report this camera and recording mode.",
        camera_model.unwrap_or("unknown camera")
    )
}

#[derive(Debug, Clone)]
pub struct SonyOptions {
    /// Recorded video frame size in pixels.
    pub video_size: (f64, f64),
    /// Gyro axes → camera axes. `None`: `default_axes` for the camera body.
    pub axes: Option<Matrix3<f64>>,
    /// Shift of the image timing relative to the gyro, ms.
    pub time_offset_ms: f64,
    /// Use Sony's lens curve. `None`: only when the camera did not correct the
    /// distortion itself (with in-camera correction the picture is already rectilinear).
    pub lens_curve: Option<bool>,
    /// Focal length (mm) of frames whose lens records none, i.e. a lens without
    /// electronic contacts. Never overrides a recorded focal length.
    pub focal_length_mm: Option<f64>,
}

impl SonyOptions {
    pub fn new(video_size: (f64, f64)) -> Self {
        Self {
            video_size,
            axes: None,
            time_offset_ms: 0.3,
            lens_curve: None,
            focal_length_mm: None,
        }
    }
}

/// Which recorded gyro channel points along each of the sensor's axes, from the
/// orientation string in the file: a letter names the axis, lowercase means it
/// points the other way ("XyZ" on an A7C II: channel 2 reads −y). `None` for a
/// string that names no axes or one of them twice. A single inverted axis is
/// legitimate although it makes a mirror image: a channel may count the other
/// way, and on the A7C II it measurably does.
fn mounting(orientation: &str) -> Option<Matrix3<f64>> {
    let mut m = Matrix3::zeros();
    let mut used = [false; 3];
    if orientation.len() != 3 {
        return None;
    }
    for (row, c) in orientation.chars().enumerate() {
        let col = "XYZ".find(c.to_ascii_uppercase())?;
        if std::mem::replace(&mut used[col], true) {
            return None;
        }
        m[(row, col)] = if c.is_ascii_lowercase() { -1.0 } else { 1.0 };
    }
    Some(m)
}

/// Gyro axes to camera axes: the way the gyro is mounted (recorded in the file),
/// then the per-body calibration where we have one. The base mapping was measured
/// on ZV-E1 and A7S III ("XYZ") and A7C II ("XyZ") footage; strings that swap axes
/// (ZV-1 "xzy", RX100 VII "Yzx", RX0 II "xZY") follow telemetry-parser's definition.
pub fn default_axes(camera_model: Option<&str>, orientation: Option<&str>) -> Matrix3<f64> {
    let base = match camera_model {
        // Fitted on clips 4940 and 4944 (docs/how-it-works.md): the roll axis
        // reads 4.6% high and the gyro sits about 1° off the sensor axes.
        Some("ZV-E1") => {
            Rotation3::from_scaled_axis(Vector3::new(0.008, 0.019, 0.024)).into_inner()
                * Matrix3::from_diagonal(&Vector3::new(-1.0, -1.0, 0.9537))
        }
        // Fitted on clips 5106 and 5107 (docs/how-it-works.md): the yaw axis
        // reads 5% high; a roll scale and misalignment did not hold on held-out segments.
        Some("ILCE-7SM3") => Matrix3::from_diagonal(&Vector3::new(-1.0, -0.95, 1.0)),
        _ => Matrix3::from_diagonal(&Vector3::new(-1.0, -1.0, 1.0)),
    };
    base * orientation
        .and_then(mounting)
        .unwrap_or_else(Matrix3::identity)
}

struct Lens {
    f_px: f64,
    /// Shared by consecutive frames with the same curve (its tables take 64 kB).
    curve: Option<Arc<LensSpline>>,
}

struct LensSpline {
    theta_of_r: NaturalSpline,
    r_lin: f64,
    r_table: Vec<f64>,
    t_table: Vec<f64>,
}

impl LensSpline {
    /// `None` for a table that cannot be a lens: ray angles have to grow with the image height.
    fn new(curve: &LensCurve, f_m: f64) -> Option<Self> {
        let n = curve.coeffs.len();
        let grows = curve.coeffs.first().is_some_and(|&c| c > 0)
            && curve.coeffs.windows(2).all(|c| c[0] < c[1]);
        let scale = curve.coeff_scale.max(1.0);
        if n < 2 || !grows || curve.effective_sensor_height_nm == 0 {
            return None;
        }
        let h = curve.effective_sensor_height_nm as f64 * 1e-9 / n as f64 / f_m;
        let r: Vec<f64> = (0..=n).map(|i| i as f64 * h).collect();
        let mut y = vec![0.0];
        y.extend(
            curve
                .coeffs
                .iter()
                .map(|&c| (c as f64 / scale).to_radians()),
        );
        let theta_of_r = NaturalSpline::new(&r, &y, 1);
        let r_lin = NaturalSpline::new(&y, &r, 1).eval(THETA0);
        let (lo, hi) = (r_lin, r[n] * 1.6);
        let r_table: Vec<f64> = (0..4000)
            .map(|i| lo + (hi - lo) * i as f64 / 3999.0)
            .collect();
        let t_table = r_table.iter().map(|&x| theta_of_r.eval(x)).collect();
        Some(Self {
            theta_of_r,
            r_lin,
            r_table,
            t_table,
        })
    }

    fn theta(&self, r: f64) -> f64 {
        if r < self.r_lin {
            THETA0 * r / self.r_lin
        } else {
            self.theta_of_r.eval(r)
        }
    }

    fn radius(&self, theta: f64) -> f64 {
        if theta < THETA0 {
            theta * self.r_lin / THETA0
        } else {
            interp(&self.t_table, &self.r_table, theta)
        }
    }
}

impl Lens {
    fn unproject(&self, u: Vector2<f64>) -> Vector3<f64> {
        match &self.curve {
            None => Vector3::new(u.x / self.f_px, u.y / self.f_px, 1.0).normalize(),
            Some(c) => {
                let rn = u.norm() / self.f_px;
                if rn < 1e-12 {
                    return Vector3::z();
                }
                let th = c.theta(rn);
                let s = th.sin() / (rn * self.f_px);
                Vector3::new(u.x * s, u.y * s, th.cos())
            }
        }
    }

    fn project(&self, ray: &Vector3<f64>) -> Vector2<f64> {
        match &self.curve {
            None => Vector2::new(ray.x / ray.z, ray.y / ray.z) * self.f_px,
            Some(c) => {
                let rxy = ray.xy().norm();
                if rxy < 1e-12 {
                    return Vector2::zeros();
                }
                let rn = c.radius(rxy.atan2(ray.z));
                ray.xy() * (rn * self.f_px / rxy)
            }
        }
    }
}

struct Mesh {
    nx: usize,
    ny: usize,
    delta: Vec<Vector2<f64>>, // [row j][column i]
    /// Shared by the meshes of the same size, i.e. usually by the whole clip.
    basis: Arc<[CardinalBasis; 2]>,
}

impl Mesh {
    /// `previous` is the mesh of the frame before, whose spline basis is reused if it fits.
    fn new(m: &MeshRecord, previous: Option<&(MeshRecord, Arc<Self>)>) -> Option<Self> {
        let (nx, ny) = (m.divisions.0 as usize, m.divisions.1 as usize);
        if nx < 2
            || ny < 2
            || nx > 16
            || ny > 16
            || m.raw.len() != nx * ny
            || m.size.0 == 0
            || m.size.1 == 0
            || m.divisions_2d.0 == 0
            || m.divisions_2d.1 == 0
            || m.raw.iter().all(|&v| v == (0, 0))
        {
            return None;
        }
        let div = Vector2::new(m.divisions_2d.0 as f64, m.divisions_2d.1 as f64);
        let total = nx * ny;
        let delta = (0..total)
            .map(|k| {
                let (x, y) = m.raw[total - 1 - k]; // stored in reverse order
                Vector2::new(x as f64 / div.x, y as f64 / div.y)
            })
            .collect();
        let basis = match previous {
            Some((p, mesh)) if p.divisions == m.divisions && p.size == m.size => mesh.basis.clone(),
            _ => Arc::new([
                CardinalBasis::new(nx, m.size.0 as f64),
                CardinalBasis::new(ny, m.size.1 as f64),
            ]),
        };
        Some(Self {
            nx,
            ny,
            delta,
            basis,
        })
    }

    fn forward(&self, p: Vector2<f64>) -> Vector2<f64> {
        let mut wx = [0.0; 16];
        let mut wy = [0.0; 16];
        self.basis[0].weights(p.x, &mut wx[..self.nx]);
        self.basis[1].weights(p.y, &mut wy[..self.ny]);
        let mut d = Vector2::zeros();
        for (row_delta, wyj) in self.delta.chunks_exact(self.nx).zip(&wy[..self.ny]) {
            let row: Vector2<f64> = row_delta
                .iter()
                .zip(&wx[..self.nx])
                .map(|(v, w)| v * *w)
                .sum();
            d += row * *wyj;
        }
        p + d
    }

    fn inverse(&self, s: Vector2<f64>) -> Vector2<f64> {
        let mut p = s;
        for _ in 0..6 {
            p += s - self.forward(p);
        }
        p
    }
}

struct Bands {
    height: f64,
    shear: [Vector2<f64>; 8],
    starts: [Vector2<f64>; 9],
}

impl Bands {
    fn new(b: &BandsRecord, sensor_h: f64) -> Option<Self> {
        if b.values.len() != 8 || b.values.iter().all(|&v| v == (0, 0)) {
            return None;
        }
        let height = if b.unk2 > 0 {
            b.unk2 as f64
        } else {
            sensor_h / 8.0
        };
        let mut shear = [Vector2::zeros(); 8];
        let mut starts = [Vector2::zeros(); 9];
        for (k, &(x, y)) in b.values.iter().enumerate() {
            shear[k] = Vector2::new(x as f64, y as f64) / 32768.0;
            starts[k + 1] = starts[k] + shear[k] * height;
        }
        Some(Self {
            height,
            shear,
            starts,
        })
    }

    fn shift(&self, y: f64) -> Vector2<f64> {
        let k = (y / self.height).floor().clamp(0.0, 7.0) as usize;
        self.starts[k] + self.shear[k] * (y - k as f64 * self.height)
    }
}

struct FrameGeom {
    row0_ms: f64,
    readout_ms: f64,
    sensor: Vector2<f64>,
    origin: Vector2<f64>,
    size: Vector2<f64>,
    lens: Lens,
    mesh: Option<Arc<Mesh>>,
    bands: Option<Bands>,
}

/// What a frame takes over from the frame before when its tables are the same.
#[derive(Default)]
struct Shared {
    curve: Option<(LensCurve, f64, Arc<LensSpline>)>,
    mesh: Option<(MeshRecord, Arc<Mesh>)>,
}

/// Shift (sensor px) and roll (rad) of the sensor or a lens group over time.
#[derive(Default)]
struct ShiftSeries {
    t: Vec<f64>,
    x: Vec<f64>,
    y: Vec<f64>,
    roll: Vec<f64>,
}

impl ShiftSeries {
    fn new(mut samples: Vec<[f64; 4]>) -> Self {
        samples.sort_by(|a, b| a[0].total_cmp(&b[0]));
        samples.dedup_by(|b, a| b[0] - a[0] <= 1e-6);
        let column = |k: usize| samples.iter().map(|s| s[k]).collect::<Vec<_>>();
        if samples.len() < 2 || samples.iter().all(|s| s[1..] == [0.0; 3]) {
            return Self::default(); // nothing moves
        }
        Self {
            t: column(0),
            x: column(1),
            y: column(2),
            roll: column(3),
        }
    }

    fn at(&self, t: f64) -> (Vector2<f64>, f64) {
        if self.t.is_empty() {
            return (Vector2::zeros(), 0.0);
        }
        (
            Vector2::new(interp(&self.t, &self.x, t), interp(&self.t, &self.y, t)),
            interp(&self.t, &self.roll, t),
        )
    }
}

pub struct SonyModel {
    frames: Vec<FrameGeom>,
    video: Vector2<f64>,
    gyro_t: Vec<f64>,
    gyro_q: Vec<UnitQuaternion<f64>>,
    ibis: ShiftSeries,
    oss: ShiftSeries,
}

/// While the lens zooms, its focal length arrives in coarse steps (0.3–6 mm from
/// one frame to the next). A step would make the correction jump, so a changing
/// focal length is averaged over a few frames; a constant one is left alone.
fn smooth_focal(frames: &mut [FrameGeom]) {
    const RADIUS: usize = 4;
    let recorded: Vec<f64> = frames.iter().map(|f| f.lens.f_px).collect();
    let n = recorded.len();
    for (k, frame) in frames.iter_mut().enumerate() {
        let near = &recorded[k.saturating_sub(RADIUS)..(k + RADIUS + 1).min(n)];
        if near.iter().all(|&f| f == recorded[k]) {
            continue;
        }
        let (mut sum, mut total) = (0.0, 0.0);
        for o in -(RADIUS as isize)..=RADIUS as isize {
            let j = (k as isize + o).clamp(0, n as isize - 1) as usize;
            let w = 1.0 - o.unsigned_abs() as f64 / (RADIUS + 1) as f64;
            sum += recorded[j].ln() * w;
            total += w;
        }
        frame.lens.f_px = (sum / total).exp();
    }
}

/// Clock of a shift table: ticks per second, microseconds unless the file says otherwise.
fn ticks(rate: Option<i32>) -> f64 {
    f64::from(rate.filter(|&r| r > 0).unwrap_or(1_000_000))
}

fn rot2(angle: f64) -> Matrix2<f64> {
    let (s, c) = angle.sin_cos();
    Matrix2::new(c, -s, s, c)
}

impl SonyModel {
    pub fn new(clip: &SonyClip, opts: &SonyOptions) -> Result<Self, String> {
        let camera = clip.camera_model.as_deref();
        // Checked first: such clips lack the imager data too
        if clip.frames.iter().all(|f| f.gyro.is_none()) {
            return Err(no_gyro(camera));
        }
        let imagers = || clip.frames.iter().map(|f| &f.imager);
        let sensor_px = imagers()
            .find_map(|i| i.sensor_px)
            .filter(|&(w, h)| w > 0 && h > 0)
            .ok_or_else(|| incomplete(camera, "sensor size"))?;
        let pitch_nm = imagers()
            .find_map(crate::Imager::pixel_pitch_nm)
            .filter(|p| p.is_finite() && *p > 0.0)
            .ok_or_else(|| incomplete(camera, "pixel size"))?;
        let sensor = Vector2::new(sensor_px.0 as f64, sensor_px.1 as f64);
        let video = Vector2::new(opts.video_size.0, opts.video_size.1);
        let orientation = clip
            .frames
            .iter()
            .find_map(|f| f.gyro.as_ref()?.orientation.clone());
        let axes = opts
            .axes
            .unwrap_or_else(|| default_axes(camera, orientation.as_deref()));

        let mut frames = Vec::with_capacity(clip.frames.len());
        let mut shared = Shared::default();
        for f in &clip.frames {
            frames.push(Self::frame_geom(f, sensor, pitch_nm, opts, &mut shared)?);
        }
        smooth_focal(&mut frames);

        // Gyro samples on the camera's packet timeline: frame time + offset + i / rate
        let mut samples: Vec<(f64, Vector3<f64>)> = Vec::new();
        for f in &clip.frames {
            let Some(g) = &f.gyro else { continue };
            for (i, v) in g.scaled().enumerate() {
                let mut w = Vector3::new(v[0], v[1], v[2]);
                if !g.si_unit {
                    w *= std::f64::consts::PI / 180.0;
                }
                samples.push((
                    f.timestamp_ms + g.offset_ms + i as f64 * 1000.0 / g.rate_hz,
                    axes * w,
                ));
            }
        }
        if samples.len() < 2 {
            return Err(no_gyro(camera));
        }
        samples.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut gyro_t = Vec::with_capacity(samples.len());
        let mut gyro_q = Vec::with_capacity(samples.len());
        let mut q = UnitQuaternion::identity();
        let mut prev_t = samples[0].0;
        for (t, w) in samples {
            q *= UnitQuaternion::from_scaled_axis(w * ((t - prev_t) / 1000.0));
            prev_t = t;
            gyro_t.push(t);
            gyro_q.push(q);
        }

        Ok(Self {
            frames,
            video,
            gyro_t,
            gyro_q,
            ibis: Self::ibis_series(clip, pitch_nm),
            oss: Self::oss_series(clip, pitch_nm),
        })
    }

    fn frame_geom(
        f: &SonyFrame,
        sensor: Vector2<f64>,
        pitch_nm: f64,
        opts: &SonyOptions,
        shared: &mut Shared,
    ) -> Result<FrameGeom, String> {
        let im = &f.imager;
        let origin = im
            .window_origin
            .map_or(Vector2::zeros(), |o| Vector2::new(o.0 as f64, o.1 as f64));
        let size = im
            .window_size
            .filter(|s| s.0 > 0.0 && s.1 > 0.0)
            .map_or(sensor, |s| Vector2::new(s.0 as f64, s.1 as f64));
        // Some bodies report a sensor smaller than the window they capture:
        // then the window is taken as centred
        let sensor = sensor.zip_zip_map(&origin, &size, |sensor, origin, size| {
            if origin + size > sensor + 1.0 {
                size + 2.0 * origin
            } else {
                sensor
            }
        });
        let row0_ms = f.timestamp_ms + im.first_frame_ts_ms.unwrap_or(0.0)
            - im.exposure_ms.unwrap_or(0.0) / 2.0
            + opts.time_offset_ms;
        let pitch_m = pitch_nm * 1e-9;
        let lens_mm = f.focal_length_mm.map(f64::from).filter(|&mm| mm > 0.0);
        let curve_mm = f
            .lens_curve
            .as_ref()
            .map(|c| c.focal_length_nm as f64 * 1e-6)
            .filter(|&mm| mm > 0.0);
        // The curve's focal length is the more precise one, but some lenses state
        // their curve for a nominal focal length (8 mm on a 105 mm lens)
        let nominal =
            matches!((curve_mm, lens_mm), (Some(c), Some(l)) if (c / l - 1.0).abs() > 0.5);
        let f_m = curve_mm
            .filter(|_| !nominal)
            .or(lens_mm)
            .or(opts.focal_length_mm.filter(|&mm| mm > 0.0))
            .ok_or(NO_FOCAL_LENGTH)?
            * 1e-3;
        let use_curve = !nominal && opts.lens_curve.unwrap_or(f.distortion_comp != Some(true));
        let curve = match f.lens_curve.as_ref().filter(|_| use_curve) {
            Some(c) => match &shared.curve {
                Some((prev, prev_f_m, spline)) if prev == c && *prev_f_m == f_m => {
                    Some(spline.clone())
                }
                _ => {
                    let spline = LensSpline::new(c, f_m).map(Arc::new);
                    shared.curve = spline.clone().map(|s| (c.clone(), f_m, s));
                    spline
                }
            },
            None => None,
        };
        let mesh = match &f.mesh {
            Some(m) => match &shared.mesh {
                Some((prev, mesh)) if prev == m => Some(mesh.clone()),
                _ => {
                    let mesh = Mesh::new(m, shared.mesh.as_ref()).map(Arc::new);
                    if let Some(mesh) = &mesh {
                        shared.mesh = Some((m.clone(), mesh.clone()));
                    }
                    mesh
                }
            },
            None => None,
        };
        Ok(FrameGeom {
            row0_ms,
            readout_ms: im.readout_ms.unwrap_or(0.0),
            sensor,
            origin,
            size,
            lens: Lens {
                f_px: f_m / pitch_m,
                curve,
            },
            mesh,
            bands: f.bands.as_ref().and_then(|b| Bands::new(b, sensor.y)),
        })
    }

    fn ibis_series(clip: &SonyClip, pitch_nm: f64) -> ShiftSeries {
        let mut samples = Vec::new();
        for f in &clip.frames {
            let per_second = ticks(f.imager.ibis_tick_rate);
            for (i, v) in f.ibis_shift.iter().enumerate() {
                let roll = f
                    .ibis_roll
                    .get(i)
                    .map_or(0.0, |r| (f64::from(r.z) / 1000.0).to_radians());
                samples.push([
                    f.timestamp_ms + f64::from(v.t) * 1000.0 / per_second,
                    f64::from(v.x) / pitch_nm,
                    f64::from(v.y) / pitch_nm,
                    roll,
                ]);
            }
        }
        ShiftSeries::new(samples)
    }

    /// Movement of the lens's stabilizing group, as the shift of the picture on
    /// the sensor. Same table as the sensor shift and the opposite sign, after
    /// Gyroflow; we have not had a clip from such a lens to measure it on.
    fn oss_series(clip: &SonyClip, pitch_nm: f64) -> ShiftSeries {
        let mut samples = Vec::new();
        for f in &clip.frames {
            let Oss::Samples(table) = &f.oss else {
                continue;
            };
            let per_second = ticks(f.oss_tick_rate);
            samples.extend(table.iter().map(|v| {
                [
                    f.timestamp_ms + f64::from(v.t) * 1000.0 / per_second,
                    f64::from(v.x) / pitch_nm,
                    f64::from(v.y) / pitch_nm,
                    0.0,
                ]
            }));
        }
        ShiftSeries::new(samples)
    }

    fn orientation(&self, t: f64) -> UnitQuaternion<f64> {
        let ts = &self.gyro_t;
        let t = t.clamp(ts[0], ts[ts.len() - 1]);
        let k = ts
            .partition_point(|&x| x < t)
            .saturating_sub(1)
            .min(ts.len() - 2);
        let a = (t - ts[k]) / (ts[k + 1] - ts[k]).max(1e-9);
        slerp(&self.gyro_q[k], &self.gyro_q[k + 1], a)
    }

    fn row_time(&self, frame: usize, y_sensor: f64) -> f64 {
        let g = &self.frames[frame];
        g.row0_ms + g.readout_ms * y_sensor / g.sensor.y
    }

    /// Shift of the sensor relative to the picture the lens throws on it, and the sensor's roll.
    fn shift(&self, t: f64) -> (Vector2<f64>, f64) {
        let (sensor, roll) = self.ibis.at(t);
        (sensor - self.oss.at(t).0, roll)
    }

    fn recorded_to_physical(&self, frame: usize, q: Vector2<f64>) -> Vector2<f64> {
        let g = &self.frames[frame];
        let p_b = g.origin + q.component_mul(&g.size).component_div(&self.video);
        let mut p = p_b;
        if let Some(b) = &g.bands {
            p = p_b + b.shift(p_b.y);
            p = p_b + b.shift(p.y);
        }
        g.mesh.as_ref().map_or(p, |m| m.forward(p))
    }

    fn physical_to_recorded(&self, frame: usize, s: Vector2<f64>) -> Vector2<f64> {
        let g = &self.frames[frame];
        let mut p = g.mesh.as_ref().map_or(s, |m| m.inverse(s));
        if let Some(b) = &g.bands {
            p -= b.shift(p.y);
        }
        (p - g.origin)
            .component_mul(&self.video)
            .component_div(&g.size)
    }
}

impl CameraModel for SonyModel {
    fn frame_count(&self) -> usize {
        self.frames.len()
    }

    fn video_size(&self) -> (f64, f64) {
        (self.video.x, self.video.y)
    }

    fn base_focal(&self, frame: usize) -> f64 {
        let g = &self.frames[frame];
        g.lens.f_px * self.video.x / g.size.x
    }

    fn recorded_to_world(&self, frame: usize, q: Vector2<f64>) -> Vector3<f64> {
        let g = &self.frames[frame];
        let s = self.recorded_to_physical(frame, q);
        let t = self.row_time(frame, s.y);
        let (d, rho) = self.shift(t);
        let u = rot2(rho) * (s - g.sensor / 2.0) + d;
        self.orientation(t) * g.lens.unproject(u)
    }

    fn world_to_recorded(&self, frame: usize, ray: &Vector3<f64>) -> Vector2<f64> {
        let g = &self.frames[frame];
        let centre = g.sensor / 2.0;
        let mut s = centre;
        for _ in 0..3 {
            let t = self.row_time(frame, s.y);
            let u = g.lens.project(&(self.orientation(t).inverse() * ray));
            let (d, rho) = self.shift(t);
            s = centre + rot2(-rho) * (u - d);
        }
        self.physical_to_recorded(frame, s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Imager, ImuBlock, TimedXyz};

    #[test]
    fn zve1_axes_match_the_fit() {
        // The matrix the Python fit used: active rotation by the rotation vector
        // (0.008, 0.019, 0.024) applied after diag(−1, −1, 0.9537)
        let m = default_axes(Some("ZV-E1"), Some("XYZ"));
        #[rustfmt::skip]
        let expected = Matrix3::new(
            -0.999_531_539, 0.023_920_003, 0.018_208_825,
            -0.024_071_990, -0.999_680_027, -0.007_410_902,
            0.018_900_838, -0.008_226_646, 0.953_497_356,
        );
        assert!((m - expected).abs().max() < 1e-8, "{m}");
    }

    #[test]
    fn a7s3_axes_scale_yaw() {
        let m = default_axes(Some("ILCE-7SM3"), Some("XYZ"));
        assert_eq!(m, Matrix3::from_diagonal(&Vector3::new(-1.0, -0.95, 1.0)));
    }

    /// Two frames of an A7S III clip (8.4 µm pixels) with a lens that may report its focal length.
    fn clip(focal_length_mm: Option<f32>) -> SonyClip {
        let frame = |timestamp_ms| SonyFrame {
            timestamp_ms,
            duration_ms: 20.0,
            imager: Imager {
                sensor_px: Some((4240, 2392)),
                pixel_pitch: Some((8400, 8400)),
                ..Imager::default()
            },
            gyro: Some(ImuBlock {
                rate_hz: 2000.0,
                offset_ms: 0.0,
                counts_per_unit: 65.5,
                si_unit: false,
                orientation: None,
                zero_offset: None,
                samples: vec![[0, 0, 0]; 40],
            }),
            accel: None,
            ibis_shift: Vec::new(),
            ibis_roll: Vec::new(),
            oss: Oss::Absent,
            oss_tick_rate: None,
            focal_length_mm,
            focus_distance_m: None,
            distortion_comp: None,
            lens_curve: None,
            mesh: None,
            bands: None,
            capture_fps: Some(50.0),
        };
        SonyClip {
            camera_model: Some("ILCE-7SM3".to_owned()),
            lens_model: None,
            has_breathing_profile: false,
            rotation_deg: 0,
            filled_frames: 0,
            frames: vec![frame(0.0), frame(20.0)],
        }
    }

    #[test]
    fn a_lens_without_contacts_needs_a_focal_length() {
        let mut opts = SonyOptions::new((3840.0, 2160.0));
        let err = SonyModel::new(&clip(None), &opts).err();
        assert_eq!(err.as_deref(), Some(NO_FOCAL_LENGTH));
        opts.focal_length_mm = Some(0.0);
        assert!(SonyModel::new(&clip(None), &opts).is_err());

        opts.focal_length_mm = Some(14.0);
        let model = SonyModel::new(&clip(None), &opts).unwrap();
        assert!((model.frames[0].lens.f_px - 14e-3 / 8.4e-6).abs() < 1e-9);
        // a focal length the lens records always wins
        let model = SonyModel::new(&clip(Some(35.0)), &opts).unwrap();
        assert!((model.frames[1].lens.f_px - 35e-3 / 8.4e-6).abs() < 1e-9);
    }

    #[test]
    fn a_clip_without_motion_data_says_so() {
        // Like C2844 (4K 100p): no gyro and no imager group, but a focal length
        let mut c = clip(Some(50.0));
        for f in &mut c.frames {
            f.gyro = None;
            f.imager = Imager::default();
        }
        let err = SonyModel::new(&c, &SonyOptions::new((3840.0, 2160.0))).err();
        assert_eq!(err, Some(no_gyro(Some("ILCE-7SM3"))));
    }

    #[test]
    fn other_bodies_use_the_base_mapping() {
        let base = Matrix3::from_diagonal(&Vector3::new(-1.0, -1.0, 1.0));
        for body in [Some("ILCE-7M4"), Some("ILME-FX3"), None] {
            assert_eq!(default_axes(body, Some("XYZ")), base);
            assert_eq!(default_axes(body, None), base);
        }
        // strings that do not name three axes
        for odd in ["", "XY", "XXZ", "XYQ", "XYZX"] {
            assert_eq!(default_axes(None, Some(odd)), base, "{odd}");
        }
    }

    #[test]
    fn the_gyro_mounting_recorded_in_the_file_is_used() {
        #[rustfmt::skip]
        let expected = [
            // measured on an A7C II clip
            ("ILCE-7CM2", "XyZ", Matrix3::new(-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0)),
            // documented strings of bodies we have no footage of
            ("ZV-1", "xzy", Matrix3::new(1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0, 0.0)),
            ("DSC-RX100M7", "Yzx", Matrix3::new(0.0, -1.0, 0.0, 0.0, 0.0, 1.0, -1.0, 0.0, 0.0)),
            ("DSC-RX0M2", "xZY", Matrix3::new(1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 1.0, 0.0)),
        ];
        for (body, orientation, axes) in expected {
            assert_eq!(default_axes(Some(body), Some(orientation)), axes, "{body}");
        }
    }

    /// Where the model sees a ray that points a little to the right and down of the axis.
    fn seen(clip: &SonyClip) -> Vector2<f64> {
        let model = SonyModel::new(clip, &SonyOptions::new((3840.0, 2160.0))).unwrap();
        let ray = Vector3::new(0.05, 0.03, 1.0).normalize();
        let q = model.world_to_recorded(1, &ray);
        let back = model.recorded_to_world(1, q);
        assert!((back - ray).norm() < 1e-9, "both directions agree: {back}");
        q
    }

    #[test]
    fn sensor_and_lens_shift_move_the_picture_in_opposite_directions() {
        let shift = |x, y| {
            (0..3)
                .map(|k| TimedXyz {
                    t: k * 10_000,
                    x,
                    y,
                    z: 0,
                })
                .collect::<Vec<_>>()
        };
        let still = seen(&clip(Some(35.0)));
        let mut sensor = clip(Some(35.0));
        let mut lens = clip(Some(35.0));
        let mut both = clip(Some(35.0));
        for n in 0..2 {
            sensor.frames[n].ibis_shift = shift(84_000, -42_000);
            lens.frames[n].oss = Oss::Samples(shift(84_000, -42_000));
            both.frames[n].ibis_shift = shift(84_000, -42_000);
            both.frames[n].oss = Oss::Samples(shift(84_000, -42_000));
        }
        // 84 µm are 10 sensor pixels of 8.4 µm
        let scale = 3840.0 / 4240.0;
        let moved = seen(&sensor) - still;
        assert!((moved.x + 10.0 * scale).abs() < 1e-6, "{moved}");
        assert!((seen(&lens) - still + moved).norm() < 1e-6);
        assert!((seen(&both) - still).norm() < 1e-6);
    }

    #[test]
    fn implausible_lens_curves_are_ignored() {
        let curve = |focal_mm: u64, coeffs: Vec<u16>| LensCurve {
            focal_length_nm: focal_mm * 1_000_000,
            effective_sensor_height_nm: 21_600_000,
            coeff_scale: 200.0,
            coeffs,
        };
        let with = |c: LensCurve| {
            let mut clip = clip(Some(105.0));
            clip.frames
                .iter_mut()
                .for_each(|f| f.lens_curve = Some(c.clone()));
            let model = SonyModel::new(&clip, &SonyOptions::new((3840.0, 2160.0))).unwrap();
            let lens = &model.frames[0].lens;
            (lens.f_px * 8.4e-3, lens.curve.is_some())
        };
        let good: Vec<u16> = (1..=10).map(|k| k * 200).collect();
        let (mm, curved) = with(curve(104, good.clone()));
        assert!(
            (mm - 104.0).abs() < 1e-9 && curved,
            "the curve's own value is more precise"
        );
        // a curve stated for a nominal 8 mm on a 105 mm lens
        let (mm, curved) = with(curve(8, good));
        assert!((mm - 105.0).abs() < 1e-9 && !curved);
        // tables that do not grow
        assert!(!with(curve(104, vec![0; 10])).1);
        assert!(!with(curve(104, vec![100, 200, 200, 300])).1);
    }

    #[test]
    fn a_window_larger_than_the_reported_sensor_is_taken_as_centred() {
        let mut c = clip(Some(35.0));
        for f in &mut c.frames {
            f.imager.window_origin = Some((40.0, 20.0));
            f.imager.window_size = Some((4240.0, 2385.0));
        }
        let model = SonyModel::new(&c, &SonyOptions::new((3840.0, 2160.0))).unwrap();
        assert_eq!(model.frames[0].sensor, Vector2::new(4320.0, 2425.0));
        let centre = model.world_to_recorded(0, &Vector3::z());
        assert!((centre - Vector2::new(1920.0, 1080.0)).norm() < 1e-9);
    }

    #[test]
    fn a_changing_focal_length_is_evened_out_and_a_constant_one_kept() {
        let mut c = clip(Some(24.0));
        let frame = c.frames[1].clone();
        for n in 2..60 {
            let mm = if n < 30 {
                24.0
            } else {
                24.0 + (n / 6 - 4) as f32
            };
            c.frames.push(SonyFrame {
                timestamp_ms: f64::from(n) * 20.0,
                focal_length_mm: Some(mm),
                ..frame.clone()
            });
        }
        let model = SonyModel::new(&c, &SonyOptions::new((3840.0, 2160.0))).unwrap();
        let mm: Vec<f64> = model.frames.iter().map(|f| f.lens.f_px * 8.4e-3).collect();
        assert!(mm[..20].iter().all(|m| (m - 24.0).abs() < 1e-9));
        let steps: Vec<f64> = mm.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(
            steps.iter().all(|&s| (-1e-9..0.35).contains(&s)),
            "{steps:?}"
        );
    }
}
