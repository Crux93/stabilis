// SPDX-License-Identifier: GPL-3.0-or-later
//! The timeline ranges file: which parts of each source file are on the timeline.
//!
//! In a render call Resolve names only the used part of that one clip (see
//! `used`). The Stabilis workflow integration (or the "Update Ranges" script)
//! writes the parts of all clips to `~/Library/Application Support/Stabilis/ranges.json`
//! (macOS; for the other systems see [`file`]):
//!
//! ```json
//! {"version": 1, "files": {"/path/C0001.MP4": {"ranges": [[300, 599]], "timeline": "…"}}}
//! ```
//!
//! Ranges are inclusive file frames, one per timeline piece of that file. The
//! crop is then chosen for all of them, so that the pieces of one shot match.
//!
//! A new version of the file is taken over only after a pause without renders,
//! so that a crop never changes during playback or in the middle of a render.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Renders further apart than this do not belong to one playback or render job.
const PAUSE: Duration = Duration::from_secs(2);

/// Windows has several ways to write the path of one file.
const WINDOWS: bool = cfg!(windows);

/// Inclusive file-frame ranges of the pieces of one file.
type Pieces = Vec<(usize, usize)>;

/// The version of the ranges file in use.
#[derive(Default)]
struct Snapshot {
    stamp: i64,
    files: HashMap<String, Pieces>,
    last_use: Option<Instant>,
}

impl Snapshot {
    /// Takes over the file's current version unless the last use was a moment ago.
    /// A file that cannot be read just now (on Windows: while it is being replaced)
    /// changes nothing; the next pause tries again.
    fn refresh(
        &mut self,
        now: Instant,
        stamp: impl FnOnce() -> i64,
        read: impl FnOnce() -> Option<String>,
    ) {
        let busy = self
            .last_use
            .is_some_and(|t| now.saturating_duration_since(t) < PAUSE);
        self.last_use = Some(now);
        if busy {
            return;
        }
        let stamp = stamp();
        if stamp == self.stamp {
            return;
        }
        let text = if stamp == 0 {
            Some(String::new())
        } else {
            read()
        };
        if let Some(text) = text {
            self.stamp = stamp;
            self.files = parse(&text, WINDOWS);
        }
    }
}

static CURRENT: Mutex<Option<Snapshot>> = Mutex::new(None);

/// Marks the end of reading a clip. That can take longer than [`PAUSE`], and the
/// wait is part of the render, not a pause between two of them.
pub fn touch() {
    let mut current = CURRENT.lock().unwrap_or_else(PoisonError::into_inner);
    current.get_or_insert_default().last_use = Some(Instant::now());
}

fn current() -> MutexGuard<'static, Option<Snapshot>> {
    let mut current = CURRENT.lock().unwrap_or_else(PoisonError::into_inner);
    let text = || std::fs::read_to_string(file()?).ok();
    current
        .get_or_insert_default()
        .refresh(Instant::now(), file_stamp, text);
    current
}

/// Location of the ranges file (the same as in `ofx/shell/platform.h`).
pub fn file() -> Option<PathBuf> {
    let (variable, folder) = if cfg!(target_os = "macos") {
        ("HOME", "Library/Application Support/Stabilis")
    } else if WINDOWS {
        ("LOCALAPPDATA", "Stabilis")
    } else {
        ("HOME", ".local/share/Stabilis")
    };
    let base = std::env::var_os(variable).filter(|base| !base.is_empty())?;
    Some(PathBuf::from(base).join(folder).join("ranges.json"))
}

/// Version of the ranges file in use: its modification time in nanoseconds, 0 when there is none.
pub fn stamp() -> i64 {
    current().as_ref().map_or(0, |s| s.stamp)
}

fn file_stamp() -> i64 {
    file()
        .and_then(|f| f.metadata().ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
}

/// Inclusive file-frame ranges recorded for `path` (empty if none).
pub fn recorded(path: &str) -> Pieces {
    current()
        .as_ref()
        .and_then(|s| s.files.get(&key(path, WINDOWS)).cloned())
        .unwrap_or_default()
}

/// The form in which paths are compared. On Windows Resolve's scripting API, which fills the
/// ranges file, and its OpenFX host, which asks, may write the path of a file differently: in
/// upper or lower case, with `/` or `\`, with or without `\\?\` in front.
fn key(path: &str, windows: bool) -> String {
    if !windows {
        return path.to_owned();
    }
    let path = path.replace('/', "\\").to_lowercase();
    if let Some(share) = path.strip_prefix(r"\\?\unc\") {
        format!(r"\\{share}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
}

fn parse(text: &str, windows: bool) -> HashMap<String, Pieces> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return HashMap::new();
    };
    let Some(files) = json["files"].as_object() else {
        return HashMap::new();
    };
    let frame = |v: Option<&serde_json::Value>| usize::try_from(v?.as_u64()?).ok();
    let mut out: HashMap<String, Pieces> = HashMap::new();
    for (path, entry) in files {
        let Some(ranges) = entry["ranges"].as_array() else {
            continue;
        };
        let pieces = ranges
            .iter()
            .filter_map(|r| Some((frame(r.get(0))?, frame(r.get(1))?)))
            .filter(|(first, last)| first <= last);
        // One file may be listed under two spellings of its path
        out.entry(key(path, windows)).or_default().extend(pieces);
    }
    out
}

/// The recorded ranges widened by `margin` frames on each side (room for
/// transitions and small trims), clamped to a clip of `n` frames and merged.
pub fn widened(recorded: &[(usize, usize)], margin: usize, n: usize) -> Vec<Range<usize>> {
    let mut spans: Vec<Range<usize>> = recorded
        .iter()
        .filter(|&&(first, _)| first < n)
        .map(|&(first, last)| first.saturating_sub(margin)..(last + margin + 1).min(n))
        .collect();
    spans.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in spans {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_ranges_of_every_file() {
        let text = r#"{"version": 1, "files": {
            "/a/C0001.MP4": {"ranges": [[300, 599], [700, 650], [10, 20], [-5, 3], "x"], "timelines": {}},
            "/b/C0001.MP4": {"ranges": [[0, 5]]},
            "/c/C0001.MP4": {"timeline": "t"}}}"#;
        let files = parse(text, false);
        assert_eq!(files["/a/C0001.MP4"], vec![(300, 599), (10, 20)]);
        assert_eq!(files["/b/C0001.MP4"], vec![(0, 5)]);
        assert!(!files.contains_key("/c/C0001.MP4"));
        assert!(parse("not json", false).is_empty());
        assert!(parse("[1, 2]", false).is_empty());
    }

    #[test]
    fn a_path_can_be_written_in_several_ways_on_windows() {
        let same = |a: &str, b: &str, windows| key(a, windows) == key(b, windows);
        for other in [
            "d:/footage/Żółw/c0001.mp4",
            r"\\?\D:\Footage\ŻÓŁW\C0001.MP4",
            "//?/D:/Footage/żółw/C0001.MP4",
        ] {
            assert!(same(r"D:\Footage\Żółw\C0001.MP4", other, true), "{other}");
            assert!(!same(r"D:\Footage\Żółw\C0001.MP4", other, false), "{other}");
        }
        let share = r"\\Server\Share\C0001.MP4";
        assert!(same(share, r"\\?\UNC\server\share\C0001.MP4", true));
        assert!(same(share, "//server/share/C0001.MP4", true));
        assert!(!same(share, r"\\server\share\C0002.MP4", true));
        // elsewhere these are two files
        assert!(!same("/a/C0001.MP4", "/a/c0001.mp4", false));
        assert!(!same("/a/C0001.MP4", r"/a\C0001.MP4", false));

        let text = r#"{"files": {"D:\\a\\C0001.MP4": {"ranges": [[0, 5]]},
            "d:/A/c0001.mp4": {"ranges": [[50, 60]]}}}"#;
        let mut pieces = parse(text, true)[&key("D:/a/C0001.mp4", true)].clone();
        pieces.sort_unstable();
        assert_eq!(pieces, [(0, 5), (50, 60)]);
        assert_eq!(parse(text, false).len(), 2);
    }

    #[test]
    fn the_file_is_in_the_folder_of_the_system() {
        let folder = if cfg!(target_os = "macos") {
            "Library/Application Support/Stabilis/ranges.json"
        } else if cfg!(windows) {
            "Stabilis/ranges.json"
        } else {
            ".local/share/Stabilis/ranges.json"
        };
        assert!(file().unwrap().ends_with(folder));
    }

    #[test]
    fn a_new_version_waits_for_a_pause_between_renders() {
        let version = |n: usize| format!(r#"{{"files": {{"a.mp4": {{"ranges": [[0, {n}]]}}}}}}"#);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut s = Snapshot::default();
        s.refresh(at(0), || 1, || Some(version(1)));
        assert_eq!((s.stamp, s.files["a.mp4"][0]), (1, (0, 1)));
        // rendering goes on: the changed file has to wait, however long it takes
        for ms in [500, 2000, 3900] {
            s.refresh(at(ms), || 2, || Some(version(2)));
            assert_eq!(s.stamp, 1);
        }
        s.refresh(at(5900), || 2, || Some(version(2)));
        assert_eq!((s.stamp, s.files["a.mp4"][0]), (2, (0, 2)));
        // the file is locked while it is being replaced: nothing changes, and the next pause tries again
        s.refresh(at(9000), || 3, || None);
        assert_eq!((s.stamp, s.files["a.mp4"][0]), (2, (0, 2)));
        // the file was deleted
        s.refresh(at(12000), || 0, || None);
        assert!(s.stamp == 0 && s.files.is_empty());
    }

    #[test]
    fn widens_clamps_and_merges() {
        // two pieces of one shot whose margins overlap, one near the end of the file
        let r = widened(&[(300, 599), (610, 700), (860, 875), (900, 950)], 12, 876);
        assert_eq!(r, vec![288..713, 848..876]);
        assert_eq!(widened(&[(5, 10)], 12, 876), vec![0..23]);
        assert!(widened(&[], 12, 876).is_empty());
    }
}
