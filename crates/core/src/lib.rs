// SPDX-License-Identifier: GPL-3.0-or-later
//! Camera model interface, virtual-camera path solver and warp maps.
//!
//! Brand-agnostic: camera metadata arrives already decoded by a brand crate
//! (for example `stabilis-sony`), never as raw file formats.

pub mod camera;
pub mod math;
pub mod path;
pub mod warp;

pub use camera::CameraModel;
