// SPDX-License-Identifier: GPL-3.0-or-later
//! Virtual camera path and the crop that keeps it inside the recorded picture.
//!
//! The path is a smoothed version of the *recorded path*: where the picture's
//! centre points and how it is rolled, frame by frame, after whatever the camera
//! did to it (sensor shift, capture window, correction mesh). With no smoothing
//! the output is therefore the recorded framing, and the crop only grows with
//! the correction that smoothing asks for.
//!
//! One crop holds for the whole clip, so the picture never pumps. Where a
//! moment would need more crop than that, smoothing is reduced around that
//! moment only; the rest of the clip keeps the smoothing that was asked for.
//! The plan depends on nothing but the clip, the settings and the used ranges,
//! never on which frames were rendered before.

use std::ops::Range;
use std::sync::OnceLock;

use nalgebra::{Matrix3, Rotation3, UnitQuaternion, Vector2, Vector3};
use rayon::prelude::*;

use crate::camera::CameraModel;
use crate::math::slerp;
use crate::warp::output_ray;

/// Room for the resampling filter at the picture's edge, recorded pixels.
const MARGIN: f64 = 4.0;
/// Safety factor on a crop measured on the outermost pixels.
const ZOOM_SLACK: f64 = 1.005;
/// Each step of reduced smoothing is this much shorter than the one before.
const LEVEL_RATIO: f64 = 0.75;
/// −3 dB frequency (Hz) of a Gaussian of 1 s.
const GAUSS_CUTOFF: f64 = 0.1325;

#[derive(Debug, Clone)]
pub struct PathParams {
    /// Gaussian smoothing of the camera orientation, in seconds.
    pub sigma_s: f64,
    /// Largest zoom (crop) allowed; smoothing is reduced where the path does not fit.
    pub max_zoom: f64,
    pub fps: f64,
    /// Pitch and yaw faster than this (Hz) are left as recorded instead of
    /// being stabilized. In modes where the camera removes that motion better
    /// than its metadata lets us predict it (Dynamic Active), correcting it
    /// would add jitter. Roll is always stabilized. `None` stabilizes everything.
    pub keep_above_hz: Option<f64>,
}

impl Default for PathParams {
    fn default() -> Self {
        Self {
            sigma_s: 0.5,
            max_zoom: 1.3,
            fps: 25.0,
            keep_above_hz: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Plan {
    /// Virtual camera orientation (camera → world) for every frame of the model.
    pub views: Vec<UnitQuaternion<f64>>,
    /// Output focal length of every frame, in output pixels: the recorded one × zoom,
    /// so a zoom of the lens during the shot stays in the picture.
    pub focals: Vec<f64>,
    pub zoom: f64,
    /// Fraction of the planned frames where smoothing had to be reduced to stay within `max_zoom`.
    pub reduced: f64,
}

/// Gaussian average of orientations in the tangent space of each frame (zero phase).
pub fn smooth(q: &[UnitQuaternion<f64>], sigma_frames: f64) -> Vec<UnitQuaternion<f64>> {
    if sigma_frames <= 0.0 {
        return q.to_vec();
    }
    let radius = (3.0 * sigma_frames).ceil() as isize;
    let weights: Vec<f64> = (-radius..=radius)
        .map(|o| (-0.5 * (o as f64 / sigma_frames).powi(2)).exp())
        .collect();
    let total: f64 = weights.iter().sum();
    let n = q.len() as isize;
    (0..n)
        .into_par_iter()
        .map(|k| {
            let base = q[k as usize];
            let inv = base.inverse();
            let mut mean = Vector3::zeros();
            for (o, w) in (-radius..=radius).zip(&weights) {
                let j = (k + o).clamp(0, n - 1) as usize;
                mean += (inv * q[j]).scaled_axis() * *w;
            }
            base * UnitQuaternion::from_scaled_axis(mean / total)
        })
        .collect()
}

/// Gaussian average of unit vectors (edges clamped), renormalized.
fn smooth_directions(v: &[Vector3<f64>], sigma_frames: f64) -> Vec<Vector3<f64>> {
    let radius = (3.0 * sigma_frames).ceil() as isize;
    let n = v.len() as isize;
    (0..n)
        .into_par_iter()
        .map(|k| {
            let sum: Vector3<f64> = (-radius..=radius)
                .map(|o| {
                    v[(k + o).clamp(0, n - 1) as usize]
                        * (-0.5 * (o as f64 / sigma_frames).powi(2)).exp()
                })
                .sum();
            sum.normalize()
        })
        .collect()
}

/// Orientation (camera → world) of the picture as it was recorded: z where its
/// centre looks, x along its middle row.
pub fn recorded_view(model: &dyn CameraModel, frame: usize) -> UnitQuaternion<f64> {
    let (w, h) = model.video_size();
    let look = |x: f64| {
        model
            .recorded_to_world(frame, Vector2::new(x, h / 2.0))
            .normalize()
    };
    let z = look(w / 2.0);
    let along = look(w * 0.75) - look(w * 0.25);
    let x = (along - z * along.dot(&z)).normalize();
    let y = z.cross(&x);
    UnitQuaternion::from_rotation_matrix(&Rotation3::from_matrix_unchecked(Matrix3::from_columns(
        &[x, y, z],
    )))
}

/// Per frame, the world rotation from the low-passed to the actual direction
/// of the recorded picture's centre: its pitch and yaw faster than the cutoff,
/// as the camera recorded them (in-camera stabilization included).
fn fast_pointing(
    recorded: &[UnitQuaternion<f64>],
    cutoff_hz: f64,
    fps: f64,
) -> Vec<UnitQuaternion<f64>> {
    let centre: Vec<_> = recorded.iter().map(|q| q * Vector3::z()).collect();
    let low = smooth_directions(&centre, GAUSS_CUTOFF * fps / cutoff_hz);
    centre
        .iter()
        .zip(&low)
        .map(|(c, l)| {
            UnitQuaternion::rotation_between(l, c).unwrap_or_else(UnitQuaternion::identity)
        })
        .collect()
}

/// Outermost output pixel centres: corners and edge midpoints.
fn edge_points(w: f64, h: f64) -> Vec<Vector2<f64>> {
    let mut pts = Vec::new();
    for x in [0.5, w / 2.0, w - 0.5] {
        for y in [0.5, h / 2.0, h - 0.5] {
            if x != w / 2.0 || y != h / 2.0 {
                pts.push(Vector2::new(x, y));
            }
        }
    }
    pts
}

fn fits(model: &dyn CameraModel, frame: usize, view: &UnitQuaternion<f64>, focal: f64) -> bool {
    let (w, h) = model.video_size();
    edge_points(w, h).iter().all(|p| {
        let q = model.world_to_recorded(frame, &(view * output_ray(*p, focal, w, h)));
        q.x >= MARGIN && q.y >= MARGIN && q.x <= w - MARGIN && q.y <= h - MARGIN
    })
}

/// Smallest zoom at which the frame's output stays inside the recorded picture.
pub fn required_zoom(
    model: &dyn CameraModel,
    frame: usize,
    view: &UnitQuaternion<f64>,
    base_focal: f64,
) -> f64 {
    if fits(model, frame, view, base_focal) {
        return 1.0;
    }
    let (mut lo, mut hi) = (1.0, 3.0);
    for _ in 0..22 {
        let mid = 0.5 * (lo + hi);
        if fits(model, frame, view, base_focal * mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    hi
}

/// The recorded path at decreasing smoothing: level 0 is the smoothing that was
/// asked for, the last level the recorded framing itself. Levels are computed on demand.
struct Levels {
    recorded: Vec<UnitQuaternion<f64>>,
    fast: Option<Vec<UnitQuaternion<f64>>>,
    /// Smoothing of every level but the last, in frames.
    sigmas: Vec<f64>,
    paths: Vec<OnceLock<Vec<UnitQuaternion<f64>>>>,
}

impl Levels {
    fn new(model: &dyn CameraModel, params: &PathParams) -> Self {
        let recorded: Vec<_> = (0..model.frame_count())
            .into_par_iter()
            .map(|n| recorded_view(model, n))
            .collect();
        let keep = params.keep_above_hz.filter(|&hz| hz > 0.0);
        // Smoothing shorter than half a frame does nothing. With `keep_above_hz`,
        // smoothing that passes the kept band would add it twice.
        let shortest = keep.map_or(0.5, |hz| (GAUSS_CUTOFF * params.fps / hz).max(0.5));
        let mut sigmas = Vec::new();
        let mut sigma = params.sigma_s * params.fps;
        while sigma > shortest {
            sigmas.push(sigma);
            sigma *= LEVEL_RATIO;
        }
        Self {
            fast: keep
                .filter(|_| !sigmas.is_empty())
                .map(|hz| fast_pointing(&recorded, hz, params.fps)),
            recorded,
            paths: vec![OnceLock::new(); sigmas.len()],
            sigmas,
        }
    }

    fn last(&self) -> usize {
        self.sigmas.len()
    }

    fn path(&self, level: usize) -> &[UnitQuaternion<f64>] {
        let Some(&sigma) = self.sigmas.get(level) else {
            return &self.recorded;
        };
        let (recorded, fast) = (&self.recorded, &self.fast);
        self.paths[level].get_or_init(|| {
            let low = smooth(recorded, sigma);
            match fast {
                Some(fast) => low.iter().zip(fast).map(|(v, f)| f * v).collect(),
                None => low,
            }
        })
    }

    /// The path that follows a (fractional) level per frame.
    fn blend(&self, level: &[f64]) -> Vec<UnitQuaternion<f64>> {
        let last = self.last();
        let mut needed = vec![false; last + 1];
        for &l in level {
            let k = (l.floor() as usize).min(last);
            needed[k] = true;
            if l > k as f64 {
                needed[(k + 1).min(last)] = true;
            }
        }
        for (k, _) in needed.iter().enumerate().filter(|(_, n)| **n) {
            self.path(k);
        }
        let at = |k: usize, n: usize| match self.paths.get(k) {
            Some(path) => path.get().map_or(self.recorded[n], |p| p[n]),
            None => self.recorded[n],
        };
        level
            .par_iter()
            .enumerate()
            .map(|(n, &l)| {
                let k = (l.floor() as usize).min(last);
                let t = l - k as f64;
                if t <= 0.0 || k == last {
                    at(k, n)
                } else {
                    slerp(&at(k, n), &at(k + 1, n), t)
                }
            })
            .collect()
    }
}

/// A smooth curve that is nowhere below `level`: the largest value within
/// `radius` frames, averaged with a bell of the same radius.
fn smooth_envelope(level: &[f64], radius: usize) -> Vec<f64> {
    if radius == 0 || level.iter().all(|&l| l == 0.0) {
        return level.to_vec();
    }
    let n = level.len();
    let dilated: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|k| {
            level[k.saturating_sub(radius)..(k + radius + 1).min(n)]
                .iter()
                .copied()
                .fold(0.0, f64::max)
        })
        .collect();
    let r = radius as isize;
    let weights: Vec<f64> = (-r..=r)
        .map(|o| 0.5 + 0.5 * (std::f64::consts::PI * o as f64 / (r + 1) as f64).cos())
        .collect();
    let total: f64 = weights.iter().sum();
    (0..n as isize)
        .into_par_iter()
        .map(|k| {
            (-r..=r)
                .zip(&weights)
                .map(|(o, w)| dilated[(k + o).clamp(0, n as isize - 1) as usize] * w)
                .sum::<f64>()
                / total
        })
        .collect()
}

/// The level of every frame at which all of `frames` fit at `zoom`, eased in and
/// out over `radius` frames.
fn reduction(
    model: &dyn CameraModel,
    levels: &Levels,
    frames: &[usize],
    base: &[f64],
    zoom: f64,
    radius: usize,
) -> Vec<f64> {
    let fits_at = |n: usize, view: &UnitQuaternion<f64>| fits(model, n, view, base[n] * zoom);
    // The least reduction at which every frame fits on its own
    let last = levels.last();
    let mut least = vec![0.0; base.len()];
    let mut left = frames.to_vec();
    for level in 0..last {
        let path = levels.path(level);
        left = left
            .into_par_iter()
            .filter(|&n| !fits_at(n, &path[n]))
            .collect();
        for &n in &left {
            least[n] = (level + 1) as f64;
        }
        if left.is_empty() {
            break;
        }
    }
    let mut level = vec![0.0; base.len()];
    if least.iter().all(|&l| l == 0.0) {
        return level;
    }
    // A frame that no longer fits on the blended path is reduced one more step
    for _ in 0..32 {
        level = smooth_envelope(&least, radius);
        let views = levels.blend(&level);
        let outside: Vec<usize> = frames
            .par_iter()
            .copied()
            .filter(|&n| level[n] < last as f64 && !fits_at(n, &views[n]))
            .collect();
        if outside.is_empty() {
            break;
        }
        for n in outside {
            least[n] = (level[n].floor() + 1.0).min(last as f64);
        }
    }
    level
}

/// Frames from each frame to the nearest one that is used.
fn distances(used: &[bool]) -> Vec<usize> {
    let mut distance = vec![used.len(); used.len()];
    let mut nearest = used.len();
    for (d, &u) in distance.iter_mut().zip(used) {
        nearest = if u { 0 } else { nearest.saturating_add(1) };
        *d = nearest;
    }
    nearest = used.len();
    for (d, &u) in distance.iter_mut().zip(used).rev() {
        nearest = if u { 0 } else { nearest.saturating_add(1) };
        *d = nearest.min(*d);
    }
    distance
}

/// What all plans of a clip with the same smoothing share, whichever part of it is used. Every
/// value is worked out once, when a plan first asks for it: on a long recording this is nearly all
/// of the work, and every cut or trim asks for a new plan.
pub struct Paths {
    base: Vec<f64>,
    levels: Levels,
    /// Zoom that a frame needs on the path with full smoothing.
    needed: Vec<OnceLock<f64>>,
}

impl Paths {
    /// `max_zoom` of `params` does not matter.
    pub fn new(model: &dyn CameraModel, params: &PathParams) -> Self {
        let count = model.frame_count();
        Self {
            base: (0..count).map(|n| model.base_focal(n)).collect(),
            levels: Levels::new(model, params),
            needed: vec![OnceLock::new(); count],
        }
    }
}

/// Smooths the path of the whole clip and picks one zoom for the frames in
/// `ranges` (the parts that are used, e.g. every piece of one shot on the
/// timeline; none = the whole clip). Where a frame needs more than that zoom,
/// or than `max_zoom`, smoothing is reduced around it. The zoom exceeds
/// `max_zoom` only if even the recorded framing of a used frame does not fit
/// (rolling shutter or lens correction of a violent move). Frames outside the
/// ranges never enlarge it and never cost a used frame its smoothing: near the
/// used parts their edge pixels are repeated in the worst case.
/// With `keep_above_hz` the fast pitch and yaw of the recorded picture are kept.
pub fn plan(model: &dyn CameraModel, params: &PathParams, ranges: &[Range<usize>]) -> Plan {
    plan_with(model, &Paths::new(model, params), params, ranges)
}

/// [`plan`] with the `paths` of an earlier one for the same model, smoothing and frame rate.
pub fn plan_with(
    model: &dyn CameraModel,
    paths: &Paths,
    params: &PathParams,
    ranges: &[Range<usize>],
) -> Plan {
    let Paths {
        base,
        levels,
        needed: known,
    } = paths;
    let count = model.frame_count();
    let mut used = vec![false; count];
    for n in ranges.iter().flat_map(Clone::clone).filter(|&n| n < count) {
        used[n] = true;
    }
    if !used.contains(&true) {
        used.fill(true);
    }
    let frames: Vec<usize> = (0..count).filter(|&n| used[n]).collect();
    let max_zoom = params.max_zoom.max(1.0);
    let smoothest = levels.path(0);
    let needed = |views: &[UnitQuaternion<f64>], level: &[f64]| {
        frames
            .par_iter()
            .map(|&n| {
                if level[n] > 0.0 {
                    required_zoom(model, n, &views[n], base[n])
                } else {
                    *known[n].get_or_init(|| required_zoom(model, n, &smoothest[n], base[n]))
                }
            })
            .reduce(|| 1.0, f64::max)
    };
    let mut views = smoothest.to_vec();
    let mut zoom = (needed(&views, &vec![0.0; count]) * ZOOM_SLACK).min(max_zoom);
    // Eased in and out over about the smoothing time
    let radius = (params.sigma_s * params.fps * 1.5).round().max(2.0) as usize;
    // The used frames alone decide how much they are smoothed: a bump that is not
    // used must not cost them steadiness. The others give way the more, the
    // further they are from a used frame, so the path has no step at the border.
    let mut level = reduction(model, levels, &frames, base, zoom, radius);
    if frames.len() < count {
        let all: Vec<usize> = (0..count).collect();
        let every = reduction(model, levels, &all, base, zoom, radius);
        for ((l, e), d) in level.iter_mut().zip(every).zip(distances(&used)) {
            let t = (d as f64 / radius as f64).min(1.0);
            *l += (e - *l).max(0.0) * t * t * (3.0 - 2.0 * t);
        }
    }
    if level.iter().any(|&l| l > 0.0) {
        views = levels.blend(&level);
    }
    // Even the recorded framing can need more than `max_zoom`
    let needed = needed(&views, &level);
    if needed > zoom {
        zoom = needed * ZOOM_SLACK;
    }
    Plan {
        views,
        focals: base.iter().map(|f| f * zoom).collect(),
        zoom,
        reduced: frames.iter().filter(|&&n| level[n] > 0.05).count() as f64
            / frames.len().max(1) as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f64 = 1920.0;
    const H: f64 = 1080.0;

    /// A pinhole camera without rolling shutter that follows a given path.
    struct Pinhole {
        path: Vec<UnitQuaternion<f64>>,
        focal: Vec<f64>,
    }

    impl CameraModel for Pinhole {
        fn frame_count(&self) -> usize {
            self.path.len()
        }
        fn video_size(&self) -> (f64, f64) {
            (W, H)
        }
        fn base_focal(&self, frame: usize) -> f64 {
            self.focal[frame]
        }
        fn recorded_to_world(&self, frame: usize, q: Vector2<f64>) -> Vector3<f64> {
            self.path[frame] * output_ray(q, self.focal[frame], W, H)
        }
        fn world_to_recorded(&self, frame: usize, ray: &Vector3<f64>) -> Vector2<f64> {
            let r = self.path[frame].inverse() * ray;
            Vector2::new(r.x / r.z, r.y / r.z) * self.focal[frame] + Vector2::new(W, H) / 2.0
        }
    }

    /// `n` frames at 25 fps: a small 2 Hz shake, and a jolt of `jolt` rad around frame `at`.
    fn shaky(n: usize, at: usize, jolt: f64) -> Pinhole {
        let path = (0..n)
            .map(|k| {
                let shake = 0.004 * (k as f64 * 0.5).sin();
                let kick = jolt * (-0.5 * ((k as f64 - at as f64) / 3.0).powi(2)).exp();
                UnitQuaternion::from_scaled_axis(Vector3::new(shake, 0.7 * shake + kick, 0.0))
            })
            .collect();
        Pinhole {
            path,
            focal: vec![1500.0; n],
        }
    }

    fn everything_fits(model: &Pinhole, plan: &Plan, frames: Range<usize>) -> bool {
        frames
            .into_iter()
            .all(|n| fits(model, n, &plan.views[n], plan.focals[n]))
    }

    #[test]
    fn without_smoothing_the_recorded_picture_stays_as_it_is() {
        let model = shaky(50, 25, 0.02);
        let params = PathParams {
            sigma_s: 0.0,
            ..PathParams::default()
        };
        let p = plan(&model, &params, &[]);
        for (view, recorded) in p.views.iter().zip(&model.path) {
            assert!(view.angle_to(recorded) < 1e-9);
        }
        assert!(p.zoom < 1.02, "only the margin for the filter: {}", p.zoom);
        assert_eq!(p.reduced, 0.0);
    }

    #[test]
    fn a_moment_that_does_not_fit_is_smoothed_less_and_the_rest_keeps_its_smoothing() {
        let model = shaky(400, 200, 0.25);
        let free = plan(
            &model,
            &PathParams {
                max_zoom: 3.0,
                ..PathParams::default()
            },
            &[],
        );
        assert!(
            free.zoom > 1.2,
            "the jolt needs a large crop: {}",
            free.zoom
        );
        let params = PathParams {
            max_zoom: 1.1,
            ..PathParams::default()
        };
        let p = plan(&model, &params, &[]);
        assert_eq!(p.zoom, 1.1);
        assert!(everything_fits(&model, &p, 0..400));
        assert!(p.reduced > 0.0 && p.reduced < 0.4, "{}", p.reduced);
        // far from the jolt nothing changed
        for n in (0..100).chain(300..400) {
            assert!(p.views[n].angle_to(&free.views[n]) < 1e-9, "frame {n}");
        }
    }

    #[test]
    fn frames_outside_the_used_ranges_do_not_enlarge_the_crop_or_make_it_jump() {
        let model = shaky(400, 60, 0.12);
        let whole = plan(&model, &PathParams::default(), &[]);
        let used = plan(
            &model,
            &PathParams::default(),
            std::slice::from_ref(&(200..300)),
        );
        assert!(
            used.zoom < whole.zoom - 0.03,
            "{} {}",
            used.zoom,
            whole.zoom
        );
        assert!(used.focals.iter().all(|&f| f == used.focals[0]));
        assert!(everything_fits(&model, &used, 200..300));
        assert!(everything_fits(&model, &used, 0..200 - 19));
        // the path stays smooth where the reduction sets in: no step larger than the camera's own
        let step = |v: &[UnitQuaternion<f64>]| {
            v.windows(2)
                .map(|w| w[0].angle_to(&w[1]))
                .fold(0.0, f64::max)
        };
        assert!(step(&used.views) <= step(&model.path) * 1.05);
    }

    #[test]
    fn an_unused_jolt_next_to_the_used_part_does_not_cost_it_steadiness() {
        let model = shaky(400, 180, 0.25);
        let ranges = std::slice::from_ref(&(200..300));
        let p = plan(&model, &PathParams::default(), ranges);
        let free = plan(
            &model,
            &PathParams {
                max_zoom: 3.0,
                ..PathParams::default()
            },
            ranges,
        );
        assert!(free.zoom < 1.3, "{}", free.zoom);
        let whole = plan(&model, &PathParams::default(), &[]);
        assert!(whole.reduced > 0.0, "the jolt itself does not fit");
        assert_eq!(p.zoom, free.zoom);
        assert_eq!(p.reduced, 0.0);
        for n in 200..300 {
            assert!(p.views[n].angle_to(&free.views[n]) < 1e-9, "frame {n}");
        }
        assert!(everything_fits(&model, &p, 200..300));
    }

    #[test]
    fn the_recorded_framing_always_fits_even_above_the_limit() {
        // the margin for the filter needs a crop of its own
        for sigma_s in [0.0, 0.5] {
            let params = PathParams {
                sigma_s,
                max_zoom: 1.0,
                ..PathParams::default()
            };
            let model = shaky(100, 50, 0.1);
            let p = plan(&model, &params, &[]);
            assert!(p.zoom > 1.0 && p.zoom < 1.02, "{sigma_s}: {}", p.zoom);
            assert!(everything_fits(&model, &p, 0..100), "{sigma_s}");
        }
    }

    #[test]
    fn a_zoom_of_the_lens_stays_in_the_picture() {
        let mut model = shaky(200, 100, 0.0);
        for (n, f) in model.focal.iter_mut().enumerate() {
            *f = 1500.0 * (1.0 + n as f64 / 200.0);
        }
        let p = plan(&model, &PathParams::default(), &[]);
        assert!(p.zoom < 1.1, "{}", p.zoom);
        assert!((p.focals[199] / p.focals[0] - model.focal[199] / model.focal[0]).abs() < 1e-9);
    }

    #[test]
    fn values_that_are_not_numbers_do_not_hang() {
        let model = shaky(20, 10, 0.0);
        let params = PathParams {
            sigma_s: f64::NAN,
            max_zoom: f64::NAN,
            ..PathParams::default()
        };
        assert!(plan(&model, &params, &[]).zoom >= 1.0);
    }
}
