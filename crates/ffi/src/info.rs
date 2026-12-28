// SPDX-License-Identifier: GPL-3.0-or-later
//! The text of the plugin's info strip: what was recorded and what Stabilis chose.

use std::ops::Range;

use stabilis_core::path::{PathParams, Plan};
use stabilis_sony::{ClipSummary, OssStatus, SteadyShotMode};

/// How the user writes the timeline ranges file. Resolve has no workflow integrations on Linux.
const RANGES: &str = if cfg!(target_os = "linux") {
    "run Workspace > Scripts > Stabilis - Update Ranges on the Edit page"
} else {
    "open Workspace > Workflow Integrations > Stabilis"
};

/// Where the frames that the crop was chosen for come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    WholeFile,
    /// The host says which part of the clip is on the timeline.
    Clip,
    /// The whole file, because the part on the timeline needs about the same zoom.
    Calm,
    /// The timeline ranges file.
    Timeline,
    /// The range parameters.
    Set,
}

/// The focal length that the file records, a range if the lens was zoomed.
pub fn recorded_focal_length(summary: &ClipSummary) -> Option<String> {
    let (min, max) = match (&summary.focal_length_mm, &summary.curve_focal_length_mm) {
        (Some(r), _) => (f64::from(r.min), f64::from(r.max)),
        (None, Some(r)) if r.max > 0.0 => (r.min, r.max),
        _ => return None,
    };
    Some(millimetres(min, max))
}

fn millimetres(min: f64, max: f64) -> String {
    let (from, to) = (format!("{min:.0}"), format!("{max:.0}"));
    if from != to && max - min >= 0.5 {
        format!("{from}–{to} mm")
    } else {
        format!("{to} mm")
    }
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
        let focal = recorded_focal_length(summary)
            .or_else(|| entered_mm.map(|mm| format!("{mm:.0} mm (entered by hand)")));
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
                "Zoom chosen for the whole file ({frames} frames), because the used part is not known, \
                 for example when the speed changes during the clip. For the used parts only, \
                 {RANGES} (Resolve Studio)"
            ),
            Source::Calm => format!(
                "Zoom chosen for the whole file ({frames} frames): the used part needs about the same"
            ),
            Source::Clip | Source::Set if count == frames => {
                format!("Zoom chosen for the whole file ({frames} frames)")
            }
            Source::Clip => format!(
                "Zoom chosen for the used part of this clip ({count} of {frames} frames). Other pieces of \
                 the file can have another zoom: “Same zoom for the whole file” prevents that"
            ),
            Source::Timeline => format!(
                "Zoom chosen for all parts of this file that the Stabilis window or script noted on \
                 your timelines ({count} of {frames} frames)"
            ),
            Source::Set => format!(
                "Zoom chosen for the frames set under Advanced ({count} of {frames} frames)"
            ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoomed_lens_gets_a_range() {
        assert_eq!(millimetres(35.0, 35.0), "35 mm");
        assert_eq!(millimetres(34.9, 35.2), "35 mm"); // rounding of the lens, no zoom
        assert_eq!(millimetres(34.4, 34.6), "35 mm");
        assert_eq!(millimetres(34.6, 35.2), "35 mm"); // not "35–35 mm"
        assert_eq!(millimetres(20.0, 25.0), "20–25 mm");
    }
}
