// SPDX-License-Identifier: GPL-3.0-or-later
//! The interface between a brand's camera model and the stabilizer.
//!
//! Recorded pixel coordinates are continuous, x right and y down, with the
//! centre of pixel `(i, j)` at `(i + 0.5, j + 0.5)`. World rays are unit vectors.

use nalgebra::{Vector2, Vector3};

pub trait CameraModel: Send + Sync {
    fn frame_count(&self) -> usize;

    /// Size of the recorded video frame in pixels.
    fn video_size(&self) -> (f64, f64);

    /// Focal length in recorded video pixels: what one radian near the axis spans.
    fn base_focal(&self, frame: usize) -> f64;

    /// World ray seen at a recorded pixel.
    fn recorded_to_world(&self, frame: usize, q: Vector2<f64>) -> Vector3<f64>;

    /// Recorded pixel at which a world ray is seen (rolling shutter included).
    fn world_to_recorded(&self, frame: usize, ray: &Vector3<f64>) -> Vector2<f64>;
}
