// SPDX-License-Identifier: GPL-3.0-or-later
//! Sony XAVC S / XAVC HS real-time metadata (`rtmd` track) reader and camera model.
//!
//! telemetry-parser decodes the raw tags; this crate turns its generic tag
//! maps into typed per-frame records, infers how the clip was shot, and maps
//! recorded pixels to world rays.

mod frame;
mod memory;
mod model;
mod summary;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_clip;

pub use frame::*;
pub use memory::{FreeMemory, free_memory};
pub use model::*;
pub use summary::*;
