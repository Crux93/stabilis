// SPDX-License-Identifier: GPL-3.0-or-later
//! The text of the plugin's info strip: what was recorded and what Stabilis chose.

use std::ops::Range;

use stabilis_core::path::{PathParams, Plan};
use stabilis_sony::{ClipSummary, OssStatus, SteadyShotMode};

/// Where the frames that the crop was chosen for come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    WholeFile,
    /// The timeline ranges file.
    Timeline,
    /// The range parameters.
    Set,
}

/// The camera's part of the text, the same for every plan of a clip.
pub struct ClipInfo {
    recorded: String,
    /// The lens moves the picture itself and does not say how.
    unreported_oss: bool,
}

impl ClipInfo {
    /// `entered_mm`: focal length typed in for a lens that records none.
    pub fn new(summary: &ClipSummary, entered_mm: Option<f64>) -> Self {
        let named = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|s| s.chars().any(char::is_alphanumeric))
                .map(str::to_owned)
        };
        let focal = match (&summary.focal_length_mm, entered_mm) {
            (Some(r), _) if (r.max - r.min).round() >= 1.0 => {
                Some(format!("{:.0}–{:.0} mm", r.min, r.max))
            }
            (Some(r), _) => Some(format!("{:.0} mm", r.max)),
            (None, Some(mm)) => Some(format!("{mm:.0} mm (entered by hand)")),
            (None, None) => None,
        };
        let mode = (summary.mode != SteadyShotMode::Unknown)
            .then(|| format!("SteadyShot {}", summary.mode.label()));
        let parts = [
            named(&summary.camera_model),
            named(&summary.lens_model),
            focal,
            mode,
        ];
        Self {
            recorded: parts.into_iter().flatten().collect::<Vec<_>>().join(" · "),
            unreported_oss: summary.oss == OssStatus::NotReported,
        }
    }

    pub fn describe(
        &self,
        plan: &Plan,
        params: &PathParams,
        used: &[Range<usize>],
        frames: usize,
        source: Source,
    ) -> String {
        let mut zoom = format!(
            "Zoom {:.2} (at most {:.2}) · smoothing {:.2} s",
            plan.zoom, params.max_zoom, params.sigma_s
        );
        if plan.reduced > 0.0 {
            let percent = (plan.reduced * 100.0).round().max(1.0);
            zoom += &format!(", reduced in {percent:.0}% of the frames to stay within the zoom");
        }
        let count: usize = used.iter().map(ExactSizeIterator::len).sum();
        let chosen = match source {
            Source::WholeFile => format!(
                "Zoom chosen for the whole file ({frames} frames). For the parts on the timeline only, \
                 open Workspace > Workflow Integrations > Stabilis (Resolve Studio)"
            ),
            Source::Timeline => {
                format!(
                    "Zoom chosen for the parts used on your timelines ({count} of {frames} frames)"
                )
            }
            Source::Set => {
                format!(
                    "Zoom chosen for the frames set under Advanced ({count} of {frames} frames)"
                )
            }
        };
        let mut lines = vec![self.recorded.clone(), zoom, chosen];
        if self.unreported_oss {
            lines.push(
                "The lens has its own stabilization and does not record what it does: \
                 switch it off on the lens for a better result"
                    .to_owned(),
            );
        }
        lines.retain(|l| !l.is_empty());
        lines.join("\n")
    }
}
