// SPDX-License-Identifier: GPL-3.0-or-later
//! Warp maps: for output pixels, where to sample the recorded frame.

use nalgebra::{UnitQuaternion, Vector2, Vector3};
use rayon::prelude::*;

use crate::camera::CameraModel;

/// Unit ray of the virtual (pinhole) camera through output point `p`.
pub fn output_ray(p: Vector2<f64>, focal: f64, w: f64, h: f64) -> Vector3<f64> {
    Vector3::new((p.x - w / 2.0) / focal, (p.y - h / 2.0) / focal, 1.0).normalize()
}

/// Sample points of a coarse map: the centres of `step`×`step` output blocks,
/// so that bicubic upsampling with pixel-centre alignment hits them exactly,
/// plus `ring` extra points beyond every edge so interpolation near the edges
/// never extrapolates.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub step: usize,
    pub cols: usize,
    pub rows: usize,
    pub ring: usize,
}

impl Grid {
    pub fn new(width: usize, height: usize, step: usize) -> Self {
        Self {
            step,
            cols: width.div_ceil(step),
            rows: height.div_ceil(step),
            ring: 0,
        }
    }

    /// Grid with one extra ring of points around the picture (for bicubic upsampling).
    pub fn ringed(width: usize, height: usize, step: usize) -> Self {
        let g = Self::new(width, height, step);
        Self {
            cols: g.cols + 2,
            rows: g.rows + 2,
            ring: 1,
            ..g
        }
    }

    pub fn point(&self, col: usize, row: usize) -> Vector2<f64> {
        let s = self.step as f64;
        let r = self.ring as f64;
        Vector2::new(
            s * (col as f64 - r) + s / 2.0,
            s * (row as f64 - r) + s / 2.0,
        )
    }

    /// Fractional grid coordinates of output point (x, y).
    pub fn locate(&self, x: f64, y: f64) -> (f64, f64) {
        let s = self.step as f64;
        let r = self.ring as f64;
        ((x - s / 2.0) / s + r, (y - s / 2.0) / s + r)
    }
}

/// Recorded-frame position (continuous pixel coordinates) for every grid
/// point of output frame `frame`, row-major.
pub fn source_map(
    model: &dyn CameraModel,
    frame: usize,
    view: &UnitQuaternion<f64>,
    focal: f64,
    grid: &Grid,
) -> Vec<Vector2<f64>> {
    let (w, h) = model.video_size();
    (0..grid.rows * grid.cols)
        .into_par_iter()
        .map(|i| {
            let p = grid.point(i % grid.cols, i / grid.cols);
            model.world_to_recorded(frame, &(view * output_ray(p, focal, w, h)))
        })
        .collect()
}
