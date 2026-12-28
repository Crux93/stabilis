// SPDX-License-Identifier: GPL-3.0-or-later
//! The part of a clip that is on the timeline, as the host reports it during a render.
//!
//! The host gives it in the time of the render call. On Resolve's Edit and Color pages that is not
//! the file frame: the range of the source clip in this time is the whole file as long as it
//! plays on the timeline, so with 50p on a 25p timeline or at 200% speed one step of time is two
//! file frames, and a clip that plays backwards starts with the end of the file. The one file
//! frame that Resolve names per render call tells which way it plays. It also tells when the speed
//! changes during the clip: then the frames cannot be worked out, and this gives none.
//! What Resolve reports in all these cases was measured, see docs/resolve-semantics.md.

use std::collections::HashMap;
use std::ffi::c_int;
use std::hash::Hash;
use std::sync::{LazyLock, Mutex, PoisonError};

/// What the host says in one render call. All times are in its unit.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct StabilisUse {
    /// The rendered frame.
    pub time: f64,
    /// First and last frame of the clip that are used.
    pub first: f64,
    pub last: f64,
    /// Frame range of the source clip: the whole file.
    pub start: f64,
    pub end: f64,
    /// The file frame shown at `time`. Negative if the host does not say: then the time counts
    /// file frames from `start` (Resolve's Fusion page).
    pub src_frame: c_int,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
}

/// What the render calls of a clip have shown so far. It is kept, so that the crop does not depend
/// on which frame is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Finding {
    /// None: the speed changes during the clip.
    direction: Option<Direction>,
    /// A later frame did not fit what the first one had shown.
    corrected: bool,
}

impl StabilisUse {
    fn is_valid(&self) -> bool {
        // Fusion gives a start of −2e9 while the input is unknown
        [self.time, self.first, self.last, self.start, self.end]
            .iter()
            .all(|v| v.is_finite() && v.abs() < 1e9)
            && self.first <= self.last
            && self.start <= self.end
    }

    /// File frames per step of time, for a file of `count` frames.
    fn rate(&self, count: usize) -> f64 {
        count as f64 / (self.end - self.start + 1.0)
    }

    fn file_frame(&self, time: f64, direction: Direction, count: usize) -> f64 {
        self.rate(count)
            * match direction {
                Direction::Forward => time - self.start,
                Direction::Backward => self.end - time,
            }
    }

    /// First and last used file frame, not limited to the file.
    fn span(&self, direction: Direction, count: usize) -> (f64, f64) {
        let [a, b] = [self.first, self.last].map(|t| self.file_frame(t, direction, count));
        (a.min(b).floor(), a.max(b).ceil())
    }

    /// The direction in which the file frame of this call fits the time. In the middle of a file
    /// both may, then the better one counts.
    fn direction(&self, count: usize) -> Option<Direction> {
        // Up to one frame and two steps can be right: Resolve rounds the frame, the time and the
        // length of the source range (2.33 frames measured at 1.33 file frames per step). One frame
        // more for files whose metadata is not exactly as long as the video
        let tolerance = 2.0 + 2.0 * self.rate(count);
        [Direction::Forward, Direction::Backward]
            .map(|d| {
                let off = self.file_frame(self.time, d, count) - f64::from(self.src_frame);
                (off.abs(), d)
            })
            .into_iter()
            .filter(|&(off, _)| off <= tolerance)
            .reduce(|a, b| if b.0 < a.0 { b } else { a })
            .map(|(_, d)| d)
    }

    /// Whether the host counts the rendered frame to the used part. It may be one past its end.
    fn is_inside(&self) -> bool {
        (self.first - 1.0..=self.last + 1.0).contains(&self.time)
    }

    /// The frame that is shown is outside `spans` although the host says that it is used.
    pub fn is_missing_from(&self, mut spans: impl Iterator<Item = (f64, f64)>) -> bool {
        let shown = f64::from(self.src_frame);
        self.src_frame >= 0
            && self.is_inside()
            && !spans.any(|(first, last)| (first..=last).contains(&shown))
    }

    /// What is known about the clip after this call.
    fn find(&self, before: Option<Finding>, count: usize, margin: usize) -> Finding {
        let direction = self.direction(count);
        let Some(before) = before else {
            return Finding {
                direction,
                corrected: false,
            };
        };
        let Some(assumed) = before.direction else {
            return before;
        };
        let (first, last) = self.span(assumed, count);
        let widened = (first - margin as f64, last + margin as f64);
        if direction == Some(assumed) || !self.is_missing_from([widened].into_iter()) {
            return before;
        }
        // The first frame was one where several answers fit, such as the middle of a file that
        // plays backwards or a frame at which a changing speed happens to meet the average one
        Finding {
            direction: direction.filter(|_| !before.corrected),
            corrected: true,
        }
    }

    /// The first and the last used frame of a file with `count` frames.
    fn frames(&self, finding: Option<Finding>, count: usize) -> Option<(usize, usize)> {
        let (first, last) = match finding {
            Some(finding) => self.span(finding.direction?, count),
            None => (
                (self.first - self.start).round(),
                (self.last - self.start).round(),
            ),
        };
        let end = count as f64 - 1.0;
        (first <= end && last >= 0.0).then(|| (first.max(0.0) as usize, last.min(end) as usize))
    }
}

/// The findings of all clips in this session, by file and by what the host says about the clip.
pub struct Findings<K>(LazyLock<Mutex<KnownClips<K>>>);

type KnownClips<K> = HashMap<(K, [u64; 4]), Finding>;

impl<K: Clone + Eq + Hash> Findings<K> {
    pub const fn new() -> Self {
        Self(LazyLock::new(Mutex::default))
    }

    /// The first and the last file frame of the clip that are used, None if that is not known.
    /// `count`: frames of the file. `margin`: how many frames around them get the same crop.
    pub fn used_frames(
        &self,
        file: &K,
        used: &StabilisUse,
        count: usize,
        margin: usize,
    ) -> Option<(usize, usize)> {
        if count == 0 || !used.is_valid() {
            return None;
        }
        if used.src_frame < 0 {
            return used.frames(None, count);
        }
        let key = (
            file.clone(),
            [used.first, used.last, used.start, used.end].map(f64::to_bits),
        );
        let mut known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = known.get(&key).copied();
        let finding = used.find(before, count, margin);
        if before != Some(finding) {
            if known.len() >= 1024 {
                known.clear(); // a few bytes each: the bound only guards a long session
            }
            known.insert(key, finding);
        }
        used.frames(Some(finding), count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARGIN: usize = 13;

    /// A clip whose source range is 0…`length` − 1, as on the Edit and Color pages.
    fn clip(length: f64, bounds: (f64, f64), time: f64, src_frame: c_int) -> StabilisUse {
        StabilisUse {
            time,
            first: bounds.0,
            last: bounds.1,
            start: 0.0,
            end: length - 1.0,
            src_frame,
        }
    }

    fn used(calls: &[StabilisUse], count: usize) -> Vec<Option<(usize, usize)>> {
        let findings = Findings::new();
        calls
            .iter()
            .map(|c| findings.used_frames(&"clip", c, count, MARGIN))
            .collect()
    }

    /// Values that Resolve Studio 21.2.2 passed on macOS (docs/resolve-semantics.md): length of the
    /// source range, bounds, two render calls (time, SrcFrame), frames of the file, used frames.
    #[test]
    fn the_used_frames_follow_from_what_resolve_reports() {
        type Case = (
            &'static str,
            f64,
            (f64, f64),
            [(f64, c_int); 2],
            usize,
            (usize, usize),
        );
        let cases: [Case; 12] = [
            (
                "25p",
                500.0,
                (100.0, 198.0),
                [(103.0, 103), (195.0, 195)],
                500,
                (100, 198),
            ),
            (
                "50p",
                500.0,
                (100.0, 198.0),
                [(103.0, 206), (195.0, 390)],
                1000,
                (200, 396),
            ),
            (
                "23.976p",
                500.0,
                (50.0, 152.0),
                [(51.0, 48), (153.0, 145)],
                480,
                (48, 146),
            ),
            (
                "200%",
                250.0,
                (50.0, 148.0),
                [(53.0, 106), (145.0, 290)],
                500,
                (100, 296),
            ),
            (
                "50%",
                1000.0,
                (200.0, 298.0),
                [(203.0, 101), (295.0, 147)],
                500,
                (100, 149),
            ),
            (
                "133.3%",
                375.0,
                (75.0, 172.0),
                [(76.0, 100), (172.0, 227)],
                500,
                (100, 230),
            ),
            (
                "−100%",
                500.0,
                (301.0, 399.0),
                [(304.0, 195), (396.0, 103)],
                500,
                (100, 198),
            ),
            (
                "50p, 200%",
                250.0,
                (50.0, 148.0),
                [(50.0, 200), (148.0, 592)],
                1000,
                (200, 592),
            ),
            (
                "50p, −100%",
                500.0,
                (301.0, 399.0),
                [(301.0, 396), (399.0, 200)],
                1000,
                (200, 396),
            ),
            (
                "23.976p, 150%",
                333.0,
                (33.0, 134.0),
                [(34.0, 48), (132.0, 188)],
                480,
                (47, 194),
            ),
            (
                "50p as 25p, −50%",
                2000.0,
                (1205.0, 1302.0),
                [(1205.0, 397), (1302.0, 348)],
                1000,
                (348, 397),
            ),
            (
                "25p as 24p",
                520.0,
                (104.0, 205.0),
                [(105.0, 100), (206.0, 196)],
                500,
                (100, 198),
            ),
        ];
        for (name, length, bounds, calls, count, expected) in cases {
            let calls = calls.map(|(time, frame)| clip(length, bounds, time, frame));
            assert_eq!(used(&calls, count), [Some(expected); 2], "{name}");
        }
    }

    #[test]
    fn on_the_fusion_page_time_counts_file_frames_from_the_start_of_the_range() {
        let fusion = |start: f64, last: f64| StabilisUse {
            time: 3.0,
            first: 0.0,
            last,
            start,
            end: start + 876.0,
            src_frame: -1,
        };
        assert_eq!(used(&[fusion(-100.0, 98.0)], 876), [Some((100, 198))]);
        assert_eq!(used(&[fusion(0.0, 875.0)], 876), [Some((0, 875))]);
        assert_eq!(used(&[fusion(-800.0, 98.0)], 876), [Some((800, 875))]);
        assert_eq!(used(&[fusion(-2e9, 98.0)], 876), [None]); // the input is not known yet
    }

    /// Length of the source range, and the file frame at a time.
    type Curve = (f64, fn(f64) -> f64);

    /// Speed curves as Resolve plays them, for a file of 500 frames.
    const CURVES: [Curve; 5] = [
        // 100%, then 200%; 200%, then 75%; a still in the middle; 50%, 200%, 83%
        (300.0, |t| if t < 100.0 { t } else { 2.0 * t - 100.0 }),
        (400.0, |t| if t < 100.0 { 2.0 * t } else { t + 100.0 }),
        (550.0, |t| t.min(100.0).max(t - 50.0)),
        (500.0, |t| match t {
            ..100.0 => t / 2.0,
            ..200.0 => 2.0 * t - 150.0,
            _ => 250.0 + (t - 200.0) / 1.2,
        }),
        // forwards and backwards again
        (500.0, |t| t.min(499.0 - t)),
    ];

    #[test]
    fn a_changing_speed_gives_no_frames() {
        for (length, curve) in &CURVES[..4] {
            let calls =
                [50.0, 60.0, 120.0].map(|t| clip(*length, (50.0, 149.0), t, curve(t) as c_int));
            // also not where the curve crosses the average speed
            let crossing = (50..150)
                .map(f64::from)
                .map(|t| clip(*length, (50.0, 149.0), t, curve(t) as c_int));
            assert_eq!(used(&calls, 500), [None; 3], "{length}");
            let all: Vec<_> = calls.into_iter().chain(crossing).collect();
            assert_eq!(used(&all, 500), vec![None; 103], "{length}");
        }
        // A freeze frame: Resolve passes the frame of the timeline instead
        let freeze = clip(1.5e6, (90000.0, 90097.0), 90010.0, 90010);
        assert_eq!(used(&[freeze], 500), [None]);
    }

    /// Whatever part of a curve is used and whichever frame comes first: once the clip has been
    /// shown, every frame of it is among the used ones or there are none, and the crop has not
    /// changed more than twice on the way.
    #[test]
    fn no_frame_of_a_clip_is_left_out_for_long() {
        let constant: [Curve; 5] = [
            (500.0, |t| t),
            (500.0, |t| 499.0 - t),
            (250.0, |t| 2.0 * t),
            (1000.0, |t| t / 2.0),
            (375.0, |t| (t - 0.98) * 4.0 / 3.0),
        ];
        for (i, (length, curve)) in CURVES.iter().chain(&constant).enumerate() {
            for (first, last) in [(0, 60), (0, 249), (40, 200), (110, 240), (200, 249)] {
                let bounds = (f64::from(first), f64::from(last));
                let call = |t: i32| {
                    let t = f64::from(t);
                    clip(*length, bounds, t, curve(t).max(0.0) as c_int)
                };
                for start in first..=last {
                    let calls: Vec<_> = std::iter::once(start)
                        .chain(first..=last)
                        .chain(first..=last)
                        .map(call)
                        .collect();
                    let answers = used(&calls, 500);
                    let changes = answers.windows(2).filter(|w| w[0] != w[1]).count();
                    let again = calls.len() - (last - first + 1) as usize;
                    let what = format!("curve {i}, {bounds:?} from {start}");
                    assert!(changes <= 2, "{what}: {changes} changes");
                    for (call, answer) in calls.iter().zip(&answers).skip(again) {
                        assert_eq!(answer, answers.last().unwrap(), "{what}");
                        let spans = answer
                            .iter()
                            .map(|&(a, b)| (a as f64 - MARGIN as f64, b as f64 + MARGIN as f64));
                        assert!(
                            answer.is_none() || !call.is_missing_from(spans),
                            "{what}: {call:?} is not in {answer:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_frame_that_fits_both_ways_does_not_decide_for_good() {
        let bounds = (200.0, 350.0);
        let backwards = |time: f64| clip(500.0, bounds, time, 499 - time as c_int);
        // Rounding makes the first frame, in the middle of the file, look like one that plays forwards
        let mut middle = backwards(249.0);
        middle.src_frame = 249;
        let answers = used(
            &[middle, backwards(251.0), backwards(340.0), backwards(251.0)],
            500,
        );
        let forward = Some((200, 350));
        let backward = Some((149, 299));
        // The second frame is inside the wrong part, the third is not
        assert_eq!(answers, [forward, forward, backward, backward]);
    }

    #[test]
    fn a_speed_that_changes_later_is_noticed_when_a_frame_is_missing() {
        // 100% up to frame 100, then 25%, from the start of the file: the first frames fit
        let curve = |t: f64| {
            if t < 100.0 {
                t
            } else {
                100.0 + (t - 100.0) / 4.0
            }
        };
        let length = 1700.0;
        let call = |t: f64| clip(length, (0.0, 200.0), t, curve(t) as c_int);
        let answers = used(&[call(0.0), call(3.0), call(90.0), call(0.0)], 500);
        assert_eq!(answers, [Some((0, 59)), Some((0, 59)), None, None]);
        // It can change its mind once, not again and again
        let there = clip(500.0, (300.0, 400.0), 310.0, 310);
        let back = clip(500.0, (300.0, 400.0), 390.0, 109);
        let answers = used(&[there, back, there, back], 500);
        assert_eq!(answers, [Some((300, 400)), Some((99, 199)), None, None]);
    }

    #[test]
    fn frames_outside_the_used_part_change_nothing() {
        // While a clip is trimmed, frames outside its bounds are shown
        let call = |time: f64| clip(500.0, (100.0, 198.0), time, time as c_int);
        assert_eq!(
            used(&[call(120.0), call(400.0), call(0.0)], 500),
            [Some((100, 198)); 3]
        );
    }

    #[test]
    fn nonsense_from_the_host_gives_no_frames() {
        let good = clip(500.0, (100.0, 198.0), 103.0, 103);
        let nan = StabilisUse {
            first: f64::NAN,
            ..good
        };
        let backwards = StabilisUse {
            first: 198.0,
            last: 100.0,
            ..good
        };
        let empty = StabilisUse { end: -1.0, ..good };
        let past = StabilisUse {
            first: 700.0,
            last: 800.0,
            ..good
        };
        assert_eq!(used(&[nan, backwards, empty, past], 500), [None; 4]);
        assert_eq!(used(&[good], 0), [None]);
    }
}
