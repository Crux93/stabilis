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

/// The file that is shown.
#[derive(Debug, Clone, Copy)]
pub struct File {
    /// Number of frames.
    pub count: usize,
    pub fps: f64,
    /// How many frames around the used ones get the same crop.
    pub margin: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
    /// Not known. This happens in the middle of the file, where both show the same frame.
    Either,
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

    /// Steps of time in which the host plays the whole file.
    fn length(&self) -> f64 {
        self.end - self.start + 1.0
    }

    /// File frames per step of time.
    fn rate(&self, file: &File) -> f64 {
        file.count as f64 / self.length()
    }

    /// First and last used file frame if the speed does not change, not limited to the file.
    fn span(&self, direction: Direction, file: &File) -> (f64, f64) {
        let rate = self.rate(file);
        let forward = (self.first - self.start, self.last - self.start);
        let backward = (self.end - self.last, self.end - self.first);
        let (first, last) = match direction {
            Direction::Forward => forward,
            Direction::Backward => backward,
            Direction::Either => (forward.0.min(backward.0), forward.1.max(backward.1)),
        };
        ((first * rate).floor(), (last * rate).ceil())
    }

    /// How far `SrcFrame` can be from the calculated frame. Up to one frame and two steps can be
    /// right: Resolve rounds the frame, the time and the length of the source range (2.33 frames
    /// measured at 1.33 file frames per step). One frame more for files whose metadata is not
    /// exactly as long as the video.
    fn tolerance(&self, file: &File) -> f64 {
        2.0 + 2.0 * self.rate(file)
    }

    /// The direction in which the file frame of this call fits the time.
    fn direction(&self, file: &File) -> Option<Direction> {
        let fits = |steps: f64| {
            (steps * self.rate(file) - f64::from(self.src_frame)).abs() <= self.tolerance(file)
        };
        match (fits(self.time - self.start), fits(self.end - self.time)) {
            (true, true) => Some(Direction::Either),
            (true, false) => Some(Direction::Forward),
            (false, true) => Some(Direction::Backward),
            (false, false) => None,
        }
    }

    /// Whether the average speed is one that a clip often has all through: normal speed, twice or
    /// four times as fast or slow, or the file read at another common frame rate (Clip Attributes).
    /// A clip whose speed changes has any average.
    fn has_usual_speed(&self, file: &File, timeline_fps: f64) -> bool {
        let steps = file.count as f64 * timeline_fps;
        let set = [0.25, 0.5, 1.0, 2.0, 4.0].map(|speed| steps / file.fps / speed);
        let read = [24.0, 25.0, 30.0, 50.0, 60.0].map(|fps| steps / fps);
        set.into_iter()
            .chain(read)
            .flat_map(|length| [length, length * 1.001, length / 1.001]) // 24 and 23.976
            .any(|length| (length - self.length()).abs() <= 1.5)
    }

    /// Whether the first frame of the clip can look like one of a constant speed although the speed
    /// changes. All speed curves meet at both ends of the file. And a clip that starts or ends at
    /// normal speed stays close to the average as long as that is about the same.
    fn can_hide_a_change(&self, file: &File, timeline_fps: f64) -> bool {
        let normal = file.fps / timeline_fps;
        let near = 2.0 * file.margin as f64 / normal;
        let from_the_ends = (self.first - self.start).min(self.end - self.last);
        from_the_ends < near
            || from_the_ends * (self.rate(file) - normal).abs() <= self.tolerance(file)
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

    /// How the clip plays, as far as this call shows. None: the speed changes during the clip,
    /// or it may do so.
    fn first_answer(&self, file: &File, timeline_fps: f64) -> Option<Direction> {
        self.direction(file).filter(|_| {
            self.has_usual_speed(file, timeline_fps) || !self.can_hide_a_change(file, timeline_fps)
        })
    }

    /// Whether a used frame shows that the speed changes after all.
    fn contradicts(&self, direction: Direction, file: &File) -> bool {
        let (first, last) = self.span(direction, file);
        let margin = file.margin as f64;
        self.is_missing_from([(first - margin, last + margin)].into_iter())
            && self.direction(file).is_none_or(|d| d != direction)
    }

    /// The first and the last used frame of the file.
    fn frames(&self, (first, last): (f64, f64), file: &File) -> Option<(usize, usize)> {
        let end = file.count as f64 - 1.0;
        (first <= end && last >= 0.0).then(|| (first.max(0.0) as usize, last.min(end) as usize))
    }
}

/// How the clips of this session play, by file and by what the host says about the clip. The first
/// answer is kept, so that the crop does not depend on which frame is rendered. It changes
/// once at most: to None, when a frame shows that the speed changes.
pub struct Findings<K>(LazyLock<Mutex<KnownClips<K>>>);

type KnownClips<K> = HashMap<(K, [u64; 4]), Option<Direction>>;

/// A few bytes each: the limit only guards a very long session.
const MOST_CLIPS: usize = 4096;

impl<K: Clone + Eq + Hash> Findings<K> {
    pub const fn new() -> Self {
        Self(LazyLock::new(Mutex::default))
    }

    /// The first and the last file frame of the clip that are used, None if that is not known.
    pub fn used_frames(
        &self,
        key: &K,
        used: &StabilisUse,
        file: &File,
        timeline_fps: f64,
    ) -> Option<(usize, usize)> {
        let known = |v: f64| v.is_finite() && v > 0.0;
        if file.count == 0 || !used.is_valid() || !known(file.fps) || !known(timeline_fps) {
            return None;
        }
        if used.src_frame < 0 {
            let first_and_last = [used.first, used.last].map(|t| (t - used.start).round());
            return used.frames(first_and_last.into(), file);
        }
        let key = (
            key.clone(),
            [used.first, used.last, used.start, used.end].map(f64::to_bits),
        );
        let mut clips = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = clips.get(&key).copied();
        let direction = match before {
            None => used.first_answer(file, timeline_fps),
            Some(answer) => answer.filter(|&d| !used.contradicts(d, file)),
        };
        if before != Some(direction) {
            if clips.len() >= MOST_CLIPS {
                // Any frame gives the other answers again
                clips.retain(|_, answer| answer.is_none());
                if clips.len() >= MOST_CLIPS {
                    clips.clear();
                }
            }
            clips.insert(key, direction);
        }
        used.frames(used.span(direction?, file), file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: f64 = 25.0;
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

    /// The answers to these render calls, for a 25p file on a timeline with 25 fps.
    fn used(calls: &[StabilisUse], count: usize) -> Vec<Option<(usize, usize)>> {
        used_at(FPS, calls, count)
    }

    fn used_at(fps: f64, calls: &[StabilisUse], count: usize) -> Vec<Option<(usize, usize)>> {
        let findings = Findings::new();
        let file = File {
            count,
            fps,
            margin: (fps * 0.5).round() as usize,
        };
        calls
            .iter()
            .map(|c| findings.used_frames(&"clip", c, &file, FPS))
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
            let fps = match name {
                _ if name.starts_with("50p") => 50.0,
                _ if name.starts_with("23.976p") => 23.976,
                _ => FPS,
            };
            let calls = calls.map(|(time, frame)| clip(length, bounds, time, frame));
            let answers = used_at(fps, &calls, count);
            assert_eq!(answers, [Some(expected); 2], "{name}");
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
            let call = |t: i32| {
                let t = f64::from(t);
                clip(*length, (50.0, 149.0), t, curve(t) as c_int)
            };
            // also not where the curve crosses the average speed
            let calls: Vec<_> = [50, 60, 120].into_iter().chain(50..150).map(call).collect();
            assert_eq!(used(&calls, 500), vec![None; 103], "{length}");
        }
        // A freeze frame: Resolve passes the frame of the timeline instead
        let freeze = clip(1.5e6, (90000.0, 90097.0), 90010.0, 90010);
        assert_eq!(used(&[freeze], 500), [None]);
    }

    #[test]
    fn near_the_ends_of_the_file_only_a_usual_speed_is_believed() {
        // All of these are at the first frame of the file, which every speed shows first
        let at_the_start = |fps, length| used_at(fps, &[clip(length, (0.0, 99.0), 0.0, 0)], 500)[0];
        for (fps, length, last) in [
            (25.0, 500.0, 99),
            (50.0, 250.0, 198),
            (50.0, 500.0, 99), // 50%, or read as 25p
            (25.0, 250.0, 198),
            (25.0, 521.0, 96),  // read as 24p
            (59.94, 521.0, 96), // the same
            (23.976, 521.0, 96),
            (23.976, 522.0, 95), // on a timeline that counts 23.976 as 24
        ] {
            let expected = Some((0, last));
            assert_eq!(at_the_start(fps, length), expected, "{fps} {length}");
        }
        // 100% and then 25%, 200% and then 100%, 100% with a short part at 400%, a constant 110%
        for length in [1700.0, 400.0, 485.0, 455.0] {
            assert_eq!(at_the_start(25.0, length), None, "{length}");
        }
        let backwards = clip(455.0, (355.0, 454.0), 454.0, 0);
        assert_eq!(used(&[backwards], 500), [None]);
        // Further inside the file the frame tells: at 110% it has moved on by 20 frames
        let inside = clip(455.0, (200.0, 250.0), 200.0, 220);
        assert_eq!(used(&[inside], 500), [Some((219, 275))]);
        // but not in a long file with a short fast part: 100 s in, the average is still too close
        let long = clip(49_970.0, (2500.0, 3000.0), 2500.0, 2500);
        assert_eq!(used(&[long], 50_000), [None]);
    }

    #[test]
    fn in_the_middle_of_the_file_both_directions_count() {
        let backwards = |time: f64| clip(500.0, (200.0, 350.0), time, 499 - time as c_int);
        let calls = [249.0, 251.0, 340.0, 251.0].map(backwards);
        // forwards it would be 200–350, backwards it is 149–299
        assert_eq!(used(&calls, 500), [Some((149, 350)); 4]);
        let backward = Some((149, 299));
        assert_eq!(
            used(&[backwards(340.0), backwards(249.0)], 500),
            [backward; 2]
        );
    }

    #[test]
    fn a_change_of_speed_behind_a_usual_average_is_noticed_later() {
        // 50%, 200%, 83%, on average 100%: the first frames fit, at the end frame 250 is shown
        let (length, curve) = CURVES[3];
        let call = |t: f64| clip(length, (0.0, 200.0), t, curve(t) as c_int);
        let answers = used(&[0.0, 3.0, 100.0, 200.0, 0.0].map(call), 500);
        let first = Some((0, 200));
        assert_eq!(answers, [first, first, first, None, None]);
        let there = clip(500.0, (300.0, 400.0), 310.0, 310);
        let back = clip(500.0, (300.0, 400.0), 390.0, 109);
        let answers = used(&[there, back, there, back], 500);
        assert_eq!(answers, [Some((300, 400)), None, None, None]);
    }

    /// Whatever part of a clip is used and whichever frame comes first: the answer changes once at
    /// most, and then to none; at a constant speed it never changes. After the clip was shown once,
    /// no used frame is missing.
    #[test]
    fn no_used_frame_is_left_out_for_good() {
        let constant: [Curve; 6] = [
            (500.0, |t| t),
            (500.0, |t| 499.0 - t),
            (250.0, |t| 2.0 * t),
            (1000.0, |t| t / 2.0),
            (375.0, |t| (t - 0.98) * 4.0 / 3.0),
            (455.0, |t| (454.0 - t) * 500.0 / 455.0),
        ];
        for (i, (length, curve)) in constant.iter().chain(&CURVES).enumerate() {
            for (first, last) in [
                (0, 60),
                (0, 249),
                (3, 90),
                (40, 200),
                (110, 240),
                (200, 249),
            ] {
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
                    let what = format!("curve {i}, {bounds:?} from {start}");
                    assert!(
                        changes <= usize::from(i >= constant.len()),
                        "{what}: {changes}"
                    );
                    let Some((a, b)) = *answers.last().unwrap() else {
                        continue;
                    };
                    let span = (a as f64 - MARGIN as f64, b as f64 + MARGIN as f64);
                    let missing = calls.iter().find(|c| c.is_missing_from([span].into_iter()));
                    assert!(missing.is_none(), "{what}: {missing:?} is not in {span:?}");
                }
            }
        }
    }

    #[test]
    fn a_long_session_keeps_what_was_learned_about_changing_speeds() {
        let findings = Findings::new();
        let file = File {
            count: 500,
            fps: FPS,
            margin: MARGIN,
        };
        let ask = |c: &StabilisUse| findings.used_frames(&"clip", c, &file, FPS);
        let there = clip(500.0, (300.0, 400.0), 310.0, 310);
        let back = clip(500.0, (300.0, 400.0), 390.0, 109);
        assert_eq!((ask(&there), ask(&back)), (Some((300, 400)), None));
        for i in 0..2 * MOST_CLIPS {
            let last = 100.0 + i as f64 / 100.0;
            assert!(ask(&clip(500.0, (50.0, last), 60.0, 60)).is_some());
        }
        assert_eq!(ask(&there), None);
        assert!(findings.0.lock().unwrap().len() <= MOST_CLIPS);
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
