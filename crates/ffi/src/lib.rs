// SPDX-License-Identifier: GPL-3.0-or-later
//! C ABI used by the OFX shell (linked as a staticlib into the `.ofx` binary)
//! and by the Python eval harness (loaded as a cdylib through ctypes).
//!
//! Rules for every export: opaque handles, status codes instead of panics
//! (`catch_unwind` at the boundary), and calls only from C/C++ into Rust.
//! The header is `ofx/include/stabilis.h`; keep both in sync.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_int};
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use stabilis_core::CameraModel;
use stabilis_core::path::{PathParams, Paths, Plan, plan_with};
use stabilis_core::warp::{Grid, source_map};
use stabilis_sony::{
    FreeMemory, ReadError, SonyClip, SonyModel, SonyOptions, free_memory, read_clip, summarize,
};

use info::{ClipInfo, Source};
use memo::Memo;
use used::{File, Findings, StabilisUse};

mod info;
mod memo;
mod ranges;
#[cfg(any(test, not(target_os = "macos")))]
mod text;
mod used;

/// Status codes returned by the exports.
pub const STABILIS_OK: c_int = 0;
pub const STABILIS_ERROR: c_int = 1;
/// The source file cannot be read now; another try later may succeed. The caller may ask again
/// every few seconds: a file is not read each time (see `Refused`).
pub const STABILIS_ERROR_FILE: c_int = 2;
/// The picture has another shape than the clip (a timeline with another aspect ratio).
pub const STABILIS_ERROR_SHAPE: c_int = 3;

/// The plugin's log, as a user finds it (`ofx/shell/platform.h`).
const LOG: &str = if cfg!(target_os = "macos") {
    "~/Library/Logs/Stabilis/stabilis.log"
} else if cfg!(windows) {
    r"%LOCALAPPDATA%\Stabilis\Logs\stabilis.log"
} else {
    "~/.local/share/Stabilis/Logs/stabilis.log"
};

const NOT_UTF8: &str = "The path of the source file cannot be read (it is not UTF-8). Use only plain \
     letters and digits in the names of the file and its folders.";

/// A failed call: a code for the shell and a sentence for the user.
#[derive(Debug, Clone, PartialEq)]
struct Error {
    code: c_int,
    text: String,
}

impl From<String> for Error {
    fn from(text: String) -> Self {
        Self {
            code: STABILIS_ERROR,
            text,
        }
    }
}

impl From<&str> for Error {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<ReadError> for Error {
    fn from(e: ReadError) -> Self {
        Self {
            code: match e {
                ReadError::File(_) | ReadError::Memory(_) => STABILIS_ERROR_FILE,
                ReadError::Clip(_) => STABILIS_ERROR,
            },
            text: e.to_string(),
        }
    }
}

/// Parameters of a stabilized clip; part of the cache key.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct StabilisParams {
    pub smoothing_s: f64,
    pub max_zoom: f64,
    /// Frame rate the host reports. On Resolve's Edit page this is the rate of the timeline, not of
    /// the clip. It tells which speeds are usual, and stands in for the rate of a file that
    /// records none.
    pub fps: f64,
    pub video_width: f64,
    pub video_height: f64,
    /// First and last file frame (inclusive) the framing and crop are chosen
    /// for; negative means the start or the end of the file. When both are
    /// negative, the used frames are found out (see `analysis_ranges`).
    pub first_frame: c_int,
    pub last_frame: c_int,
    /// Focal length (mm) for a lens that records none (no electronic contacts);
    /// 0 = none. A focal length recorded in the file always wins.
    pub focal_length_mm: f64,
}

impl StabilisParams {
    /// The same settings with every value in the range the engine can work with.
    fn checked(mut self) -> Result<Self, Error> {
        let size = 1.0..=32768.0;
        if !(size.contains(&self.video_width) && size.contains(&self.video_height)) {
            return Err(format!(
                "The picture size {}×{} is not supported.",
                self.video_width, self.video_height
            )
            .into());
        }
        let within = |v: f64, min: f64, max: f64, default: f64| {
            if v.is_finite() {
                v.clamp(min, max)
            } else {
                default
            }
        };
        self.smoothing_s = within(self.smoothing_s, 0.0, 10.0, 0.5);
        self.max_zoom = within(self.max_zoom, 1.0, 3.0, 1.3);
        self.focal_length_mm = within(self.focal_length_mm, 0.0, 5000.0, 0.0);
        self.fps = within(self.fps, 0.0, 1000.0, 0.0);
        Ok(self)
    }
}

/// A file as it is on disk: when another file appears at the same path (the
/// next card's C0001.MP4), its key differs and nothing stale is reused.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FileId {
    path: String,
    len: u64,
    modified_ns: u128,
}

impl FileId {
    fn of(path: &str) -> Result<Self, Error> {
        let meta = std::fs::metadata(path).map_err(|e| ReadError::io(&e))?;
        let modified_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        Ok(Self {
            path: path.to_owned(),
            len: meta.len(),
            modified_ns,
        })
    }
}

/// The expensive part of opening a clip: its metadata read and turned into a
/// camera model for one picture size (seconds for a long recording). Shared by
/// every plan of the file, so new ranges or settings only plan again.
struct Analysis {
    model: SonyModel,
    known: Known,
    /// Frame rate of the file itself.
    fps: Option<f64>,
    keep_above_hz: Option<f64>,
    info: ClipInfo,
    /// By smoothing and frame rate.
    paths: Memo<[u64; 2], Paths, Error>,
}

/// A clip with its camera model and stabilized path. Immutable once built.
pub struct StabilisClip {
    analysis: Arc<Analysis>,
    plan: Plan,
    /// Frame rate the path was planned with.
    fps: f64,
    width: usize,
    height: usize,
    /// File frames the crop was chosen for; around others smoothing gives way to it.
    ranges: Vec<Range<usize>>,
    file: FileId,
    /// Frame rate that the host reports.
    host_fps: f64,
    /// What the user can know about the clip and its plan, a few lines of text.
    description: CString,
}

thread_local! {
    static LAST_ERROR: RefCell<(c_int, CString)> = RefCell::new((STABILIS_OK, CString::default()));
    static FOCAL_LENGTH: RefCell<CString> = RefCell::default();
}

fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

fn set_error(e: &Error) {
    LAST_ERROR.with(|last| *last.borrow_mut() = (e.code, c_string(&e.text)));
}

/// Message and place of the last panic, whichever thread it was on (rayon's too).
static LAST_PANIC: Mutex<String> = Mutex::new(String::new());

fn last_panic() -> MutexGuard<'static, String> {
    LAST_PANIC.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps what a panic says for the log: a program with a window has no stderr on Windows. The hook
/// belongs to the copy of Rust's standard library that is linked into the plugin, so it sees only
/// the engine's panics. Other Rust plugins in the same host have their own.
fn keep_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // On one line, and short enough for the strip on the picture
            let text = info.to_string().replace('\n', " ");
            *last_panic() = text.chars().take(300).collect();
            previous(info);
        }));
    });
}

fn guarded<T>(fallback: T, f: impl FnOnce() -> Result<T, Error>) -> T {
    keep_panics();
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            set_error(&e);
            fallback
        }
        Err(_) => {
            set_error(
                &format!(
                    "Something went wrong inside Stabilis. Please report it and attach the log ({LOG}). [{}]",
                    last_panic()
                )
                .into(),
            );
            fallback
        }
    }
}

/// File version, picture size and the focal length for a lens that records none.
type AnalysisKey = (FileId, [u64; 3]);
/// Analysis, settings, the frames the crop is chosen for and where they come from.
type PlanKey = (AnalysisKey, [u64; 3], Vec<Range<usize>>, Source);

fn analyses() -> &'static Memo<AnalysisKey, Analysis, Error> {
    static CACHE: OnceLock<Memo<AnalysisKey, Analysis, Error>> = OnceLock::new();
    CACHE.get_or_init(|| Memo::new(8))
}

fn plans() -> &'static Memo<PlanKey, StabilisClip, Error> {
    static CACHE: OnceLock<Memo<PlanKey, StabilisClip, Error>> = OnceLock::new();
    CACHE.get_or_init(|| Memo::new(32))
}

/// What is known about a file once it has been read.
#[derive(Clone)]
struct Known {
    /// Aspect ratio of the recorded picture: a picture of another shape (a
    /// vertical timeline, some thumbnails) is refused without reading the file again.
    aspect: Option<f64>,
    /// The focal length as text if every frame records it: then the parameter does not matter.
    focal_length: Option<String>,
}

fn known_files() -> MutexGuard<'static, HashMap<FileId, Known>> {
    static KNOWN: OnceLock<Mutex<HashMap<FileId, Known>>> = OnceLock::new();
    KNOWN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn remember(file: &FileId, known: &Known) {
    let mut files = known_files();
    if files.len() >= 256 && !files.contains_key(file) {
        // Any other file makes room: a few bytes each, the bound only guards a long session
        let other = files.keys().next().cloned();
        other.and_then(|f| files.remove(&f));
    }
    files.insert(file.clone(), known.clone());
}

/// On the Edit and Color pages the picture is timeline-sized: the warp is right
/// only when it is the whole recorded frame, scaled uniformly.
fn check_shape(aspect: Option<f64>, params: &StabilisParams) -> Result<(), Error> {
    let picture = params.video_width / params.video_height;
    if aspect.is_some_and(|recorded| (picture / recorded - 1.0).abs() > 0.01) {
        return Err(Error {
            code: STABILIS_ERROR_SHAPE,
            text: format!(
                "The picture ({:.0}×{:.0}) has a different shape than the clip.",
                params.video_width, params.video_height
            ),
        });
    }
    Ok(())
}

/// A file that was too long for the free memory. Reading it up to there takes gigabytes, so it is
/// read again only when a program has been closed since, and not more than twice a minute.
struct Refused {
    error: ReadError,
    at: Instant,
    /// Free right after the refusal, without what had been read.
    free: Option<FreeMemory>,
}

impl Refused {
    fn try_again(&self, now: Instant, free: Option<FreeMemory>) -> bool {
        let more = match (self.free, free) {
            (Some(then), Some(now)) => now.total >= then.total + (1 << 30),
            _ => true,
        };
        more && now.duration_since(self.at) >= Duration::from_secs(30)
    }
}

fn read(file: &FileId) -> Result<SonyClip, ReadError> {
    // One file at a time: while it is read, a long clip takes gigabytes
    static READING: LazyLock<Mutex<HashMap<FileId, Refused>>> = LazyLock::new(Mutex::default);
    let mut refused = READING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(last) = refused.get(file)
        && !last.try_again(Instant::now(), free_memory())
    {
        return Err(last.error.clone());
    }
    refused.remove(file);
    let clip = read_clip(Path::new(&file.path));
    if let Err(error @ ReadError::Memory(_)) = &clip {
        let refusal = Refused {
            error: error.clone(),
            at: Instant::now(),
            free: free_memory(),
        };
        refused.insert(file.clone(), refusal);
    }
    clip
}

fn analyse(file: &FileId, params: &StabilisParams) -> Result<Analysis, Error> {
    let clip = read(file)?;
    let summary = summarize(&clip);
    let known = Known {
        aspect: clip
            .frames
            .iter()
            .find_map(|f| f.imager.window_size)
            .filter(|&(w, h)| w > 0.0 && h > 0.0)
            .map(|(w, h)| f64::from(w) / f64::from(h)),
        focal_length: clip
            .records_focal_length()
            .then(|| info::recorded_focal_length(&summary))
            .flatten(),
    };
    remember(file, &known); // also for a clip that is refused below
    if clip.rotation_deg != 0 {
        return Err("This clip is rotated (vertical video). \
                    Stabilis cannot stabilize rotated clips yet."
            .into());
    }
    check_shape(known.aspect, params)?;
    let mut opts = SonyOptions::new((params.video_width, params.video_height));
    opts.focal_length_mm = Some(params.focal_length_mm).filter(|&mm| mm > 0.0);
    let model = SonyModel::new(&clip, &opts)?;
    Ok(Analysis {
        model,
        known,
        fps: summary.fps,
        keep_above_hz: summary.mode.keep_above_hz(),
        info: ClipInfo::new(&summary, opts.focal_length_mm),
        paths: Memo::new(2),
    })
}

fn open(
    path: &str,
    params: &StabilisParams,
    used: Option<&StabilisUse>,
) -> Result<Arc<StabilisClip>, Error> {
    let params = params.checked()?;
    let file = FileId::of(path)?;
    let known = known_files().get(&file).cloned();
    check_shape(known.as_ref().and_then(|k| k.aspect), &params)?;
    let automatic = params.first_frame < 0 && params.last_frame < 0;
    let mut recorded = if automatic {
        ranges::recorded(path)
    } else {
        Vec::new()
    };
    let focal_length_mm = if known.is_some_and(|k| k.focal_length.is_some()) {
        0.0
    } else {
        params.focal_length_mm
    };
    let analysis_key = (
        file,
        [params.video_width, params.video_height, focal_length_mm].map(f64::to_bits),
    );
    let analysis = analyses().get(&analysis_key, || analyse(&analysis_key.0, &params));
    ranges::touch();
    let analysis = analysis?;
    remember(&analysis_key.0, &analysis.known); // the analysis may be older than the list
    let fps = analysis
        .fps
        .filter(|f| f.is_finite() && *f > 0.0)
        .or(Some(params.fps).filter(|&f| f > 0.0))
        .ok_or("The frame rate of this clip is unknown.")?;
    let shown = analysis.shown_file(fps);
    let used = used.filter(|_| automatic);
    let on_timeline =
        used.and_then(|used| USED.used_frames(&analysis_key.0, used, &shown, params.fps));
    if on_timeline.is_none() && used.is_some_and(|u| is_unknown_to(&recorded, u, shown.margin)) {
        recorded.clear();
    }
    let planned = |(frames, source): (Vec<Range<usize>>, Source)| {
        let key = (
            analysis_key.clone(),
            [params.smoothing_s, params.max_zoom, params.fps].map(f64::to_bits),
            frames,
            source,
        );
        plans().get(&key, || {
            StabilisClip::plan(&params, &analysis_key.0, &analysis, fps, &key.2, source)
        })
    };
    let (frames, source) =
        analysis_ranges(&params, shown.count, shown.margin, &recorded, on_timeline);
    let clip = planned((frames, source))?;
    if source == Source::Clip {
        // Pieces of one shot get the same picture if that costs next to nothing, as on a tripod
        let whole = planned((whole_file(shown.count), Source::Calm))?;
        if is_as_good(&whole.plan, &clip.plan) {
            return Ok(whole);
        }
    }
    Ok(clip)
}

/// How the clips play that the host has shown.
static USED: Findings<FileId> = Findings::new();

/// Whether a piece can have the plan of the whole file instead of its own: the zoom is at most 1%
/// larger, and nothing in the file reduces the smoothing. Otherwise a jolt that is not on the
/// timeline would make the used part less steady.
fn is_as_good(whole: &Plan, piece: &Plan) -> bool {
    whole.reduced == 0.0 && whole.zoom <= piece.zoom * 1.01
}

/// Whether the ranges file, which has the pieces `recorded` of this file, does not have the clip
/// that is rendered. If the clip's speed changes too, nothing tells which part of it is used, and
/// a crop for the other pieces would be wrong for it.
fn is_unknown_to(recorded: &[(usize, usize)], used: &StabilisUse, margin: usize) -> bool {
    let margin = margin as f64;
    used.is_missing_from(
        recorded
            .iter()
            .map(|&(first, last)| (first as f64 - margin, last as f64 + margin)),
    )
}

impl Analysis {
    fn shown_file(&self, fps: f64) -> File {
        File {
            count: self.model.frame_count(),
            fps,
            margin: (fps * 0.5).round() as usize,
        }
    }
}

impl StabilisClip {
    fn plan(
        params: &StabilisParams,
        file: &FileId,
        analysis: &Arc<Analysis>,
        fps: f64,
        frames: &[Range<usize>],
        source: Source,
    ) -> Result<Self, Error> {
        let path_params = PathParams {
            sigma_s: params.smoothing_s,
            max_zoom: params.max_zoom,
            fps,
            keep_above_hz: analysis.keep_above_hz,
        };
        let paths = analysis
            .paths
            .get(&[params.smoothing_s, fps].map(f64::to_bits), || {
                Ok(Paths::new(&analysis.model, &path_params))
            })?;
        let plan = plan_with(&analysis.model, &paths, &path_params, frames);
        let count = analysis.model.frame_count();
        Ok(Self {
            description: c_string(&analysis.info.describe(
                &plan,
                &path_params,
                frames,
                count,
                source,
            )),
            plan,
            analysis: analysis.clone(),
            fps,
            width: params.video_width as usize,
            height: params.video_height as usize,
            ranges: frames.to_vec(),
            file: file.clone(),
            host_fps: params.fps,
        })
    }
}

/// All frames of a file with `n` frames, as one range.
fn whole_file(n: usize) -> Vec<Range<usize>> {
    std::iter::once(0..n).collect()
}

/// Frames the crop is chosen for: the requested range clamped to the file,
/// or the whole file when the range is unset or empty.
fn analysis_range(params: &StabilisParams, n: usize) -> Range<usize> {
    let last = n.saturating_sub(1);
    let pick = |f: c_int, unset: usize| usize::try_from(f).map_or(unset, |f| f.min(last));
    let (first, end) = (pick(params.first_frame, 0), pick(params.last_frame, last));
    if end < first { 0..n } else { first..end + 1 }
}

/// Frames the crop is chosen for in a file of `n` frames, and where they come from. A range that
/// was set wins. Otherwise:
///
/// - `recorded`, all pieces of the file in the timeline ranges file, so that every piece gets the
///   same crop;
/// - with `used`, the part of this clip that is on the timeline according to the host, if the
///   ranges file does not have it (it was not written since the clip was trimmed, or does not see
///   the clip) or has nothing about this file. Then every piece has a crop of its own;
/// - the whole file if neither is known.
///
/// Both are widened by `margin` frames for transitions and small trims.
fn analysis_ranges(
    params: &StabilisParams,
    n: usize,
    margin: usize,
    recorded: &[(usize, usize)],
    used: Option<(usize, usize)>,
) -> (Vec<Range<usize>>, Source) {
    if params.first_frame >= 0 || params.last_frame >= 0 {
        return (vec![analysis_range(params, n)], Source::Set);
    }
    let on_timelines = ranges::widened(recorded, margin, n);
    let source = if on_timelines.is_empty() {
        Source::Clip
    } else {
        Source::Timeline
    };
    // Its own bounds are left out when the file has them, because the two may differ by a frame:
    // then the pieces of one shot would get slightly different crops
    let missing = used.filter(|&(first, last)| {
        !on_timelines
            .iter()
            .any(|r| r.start <= first && last < r.end)
    });
    let frames = match missing {
        Some(piece) => ranges::widened(&[recorded, &[piece]].concat(), margin, n),
        None => on_timelines,
    };
    if frames.is_empty() {
        (whole_file(n), Source::WholeFile)
    } else {
        (frames, source)
    }
}

/// Library version as a NUL-terminated UTF-8 string with static lifetime.
#[unsafe(no_mangle)]
pub extern "C" fn stabilis_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

/// Message of the last failed call on this thread, a sentence for the user
/// (valid until the next call on it).
#[unsafe(no_mangle)]
pub extern "C" fn stabilis_last_error() -> *const c_char {
    LAST_ERROR.with(|e| e.borrow().1.as_ptr())
}

/// Status code of the last failed call on this thread.
#[unsafe(no_mangle)]
pub extern "C" fn stabilis_last_error_code() -> c_int {
    LAST_ERROR.with(|e| e.borrow().0)
}

/// Opens (or takes from the cache) a clip and its stabilized path. `used` is what the host says in
/// the current render call about the part of the clip that is on the timeline, NULL if it says
/// nothing; it does not matter when a range is set in `params`.
/// Returns NULL on failure; see `stabilis_last_error`.
///
/// # Safety
/// `path` must be a NUL-terminated UTF-8 string, `params` a valid pointer and `used` a valid
/// pointer or NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_open(
    path: *const c_char,
    params: *const StabilisParams,
    used: *const StabilisUse,
) -> *const StabilisClip {
    guarded(std::ptr::null(), || {
        if path.is_null() || params.is_null() {
            return Err("null argument".into());
        }
        let path = unsafe { CStr::from_ptr(path) }
            .to_str()
            .map_err(|_| NOT_UTF8)?;
        let params = unsafe { *params };
        let used = unsafe { used.as_ref() };
        Ok(Arc::into_raw(open(path, &params, used)?))
    })
}

/// Whether the crop of a clip that was opened with `used` still fits what the host says in another
/// render call. If not (0), the frame is used, but the crop was not chosen for it: the speed changes
/// during the clip, and the first frame did not show it. The engine remembers this for the whole
/// session. Open the clip again, with any frame, but not before a pause between renders, because the
/// crop changes then. (Exception: if the ranges file has only a part of this clip, a frame in that
/// part gives the old crop again.) Until then, shaky frames outside the chosen part are stabilized much less,
/// and at the edges of a few of them the outermost pixels can be repeated.
///
/// # Safety
/// `clip` must be a live handle and `used` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_covers(
    clip: *const StabilisClip,
    used: *const StabilisUse,
) -> c_int {
    if clip.is_null() || used.is_null() {
        return 1;
    }
    let (clip, used) = unsafe { (&*clip, &*used) };
    // Resolve may name frames shortly after the end; they are shown like the last one
    let end = clip.analysis.model.frame_count();
    let spans = clip.ranges.iter().map(|r| {
        let last = if r.end >= end {
            f64::INFINITY
        } else {
            r.end as f64 - 1.0
        };
        (r.start as f64, last)
    });
    if !used.is_missing_from(spans) {
        return 1;
    }
    let shown = clip.analysis.shown_file(clip.fps);
    USED.used_frames(&clip.file, used, &shown, clip.host_fps);
    0
}

/// Releases a handle from `stabilis_open`.
///
/// # Safety
/// `clip` must come from `stabilis_open` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_close(clip: *const StabilisClip) {
    if !clip.is_null() {
        drop(unsafe { Arc::from_raw(clip) });
    }
}

/// Number of metadata frames of the clip.
///
/// # Safety
/// `clip` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_frame_count(clip: *const StabilisClip) -> c_int {
    if clip.is_null() {
        return 0;
    }
    unsafe { &*clip }.analysis.model.frame_count() as c_int
}

/// Zoom (crop) chosen for the clip.
///
/// # Safety
/// `clip` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_zoom(clip: *const StabilisClip) -> f64 {
    if clip.is_null() {
        return 0.0;
    }
    unsafe { &*clip }.plan.zoom
}

/// Frame rate the clip was planned with: the file's own when it records one.
///
/// # Safety
/// `clip` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_fps(clip: *const StabilisClip) -> f64 {
    if clip.is_null() {
        return 0.0;
    }
    unsafe { &*clip }.fps
}

/// Version of the timeline ranges file in use (0 if there is none): a clip
/// opened with automatic ranges is out of date when this changes. A new version
/// is taken over only when this has not been called for about 2 s, so call it
/// for every rendered frame: then a crop does not change during a render. If a
/// single frame can take longer than that, the caller must keep the old version
/// until the render is over.
#[unsafe(no_mangle)]
pub extern "C" fn stabilis_ranges_stamp() -> i64 {
    guarded(0, || Ok(ranges::stamp()))
}

/// What Stabilis knows about the clip and chose for it, a few lines of text
/// for the user (valid as long as the handle).
///
/// # Safety
/// `clip` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_describe(clip: *const StabilisClip) -> *const c_char {
    if clip.is_null() {
        return c"".as_ptr();
    }
    unsafe { &*clip }.description.as_ptr()
}

/// The focal length that a file records, for the user: "35 mm", "20–25 mm" if the
/// lens was zoomed, "" if it records none. NULL while the file has not been read
/// (`stabilis_open` reads it, also when it then refuses the clip). Does not read
/// the file. Valid until the next call on this thread.
///
/// # Safety
/// `path` must be a NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_recorded_focal_length(path: *const c_char) -> *const c_char {
    guarded(std::ptr::null(), || {
        if path.is_null() {
            return Err("null argument".into());
        }
        let path = unsafe { CStr::from_ptr(path) }
            .to_str()
            .map_err(|_| NOT_UTF8)?;
        let file = FileId::of(path)?;
        let Some(known) = known_files().get(&file).cloned() else {
            return Ok(std::ptr::null());
        };
        Ok(FOCAL_LENGTH.with(|text| {
            *text.borrow_mut() = c_string(known.focal_length.as_deref().unwrap_or_default());
            text.borrow().as_ptr()
        }))
    })
}

/// Number of file frames the crop was chosen for.
///
/// # Safety
/// `clip` must be a live handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_analysis_frames(clip: *const StabilisClip) -> c_int {
    if clip.is_null() {
        return 0;
    }
    let n: usize = unsafe { &*clip }
        .ranges
        .iter()
        .map(ExactSizeIterator::len)
        .sum();
    c_int::try_from(n).unwrap_or(c_int::MAX)
}

/// Size of the warp map grid for a step: columns and rows, including one ring
/// of points beyond every edge. Grid point (i, j) sits at output position
/// `step·(i − 1) + step/2`, `step·(j − 1) + step/2` (continuous coordinates, y down).
///
/// # Safety
/// `clip` must be a live handle; `cols` and `rows` valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_grid(
    clip: *const StabilisClip,
    step: c_int,
    cols: *mut c_int,
    rows: *mut c_int,
) -> c_int {
    guarded(STABILIS_ERROR, || {
        if clip.is_null() || cols.is_null() || rows.is_null() || step <= 0 {
            return Err("bad argument".into());
        }
        let c = unsafe { &*clip };
        let g = Grid::ringed(c.width, c.height, step as usize);
        unsafe {
            *cols = g.cols as c_int;
            *rows = g.rows as c_int;
        }
        Ok(STABILIS_OK)
    })
}

/// Warp map of output frame `frame`: for every grid point (row-major, see
/// `stabilis_grid`), the recorded-frame position to sample, as two floats in
/// continuous pixel coordinates (y down, pixel centres at +0.5). A frame
/// before the start or past the end of the clip gets the map of the first or last one.
///
/// # Safety
/// `clip` must be a live handle and `out` must hold `2·cols·rows` floats.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stabilis_map(
    clip: *const StabilisClip,
    frame: c_int,
    step: c_int,
    out: *mut f32,
    len: usize,
) -> c_int {
    guarded(STABILIS_ERROR, || {
        if clip.is_null() || out.is_null() || step <= 0 {
            return Err("bad argument".into());
        }
        let c = unsafe { &*clip };
        let n = c.analysis.model.frame_count();
        let frame = (frame.max(0) as usize).min(n.saturating_sub(1));
        let grid = Grid::ringed(c.width, c.height, step as usize);
        if len < 2 * grid.cols * grid.rows {
            return Err(format!(
                "map buffer too small: {len} < {}",
                2 * grid.cols * grid.rows
            )
            .into());
        }
        let points = source_map(
            &c.analysis.model,
            frame,
            &c.plan.views[frame],
            c.plan.focals[frame],
            &grid,
        );
        let out = unsafe { std::slice::from_raw_parts_mut(out, len) };
        for (o, p) in out.as_chunks_mut::<2>().0.iter_mut().zip(&points) {
            *o = [p.x as f32, p.y as f32];
        }
        Ok(STABILIS_OK)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_nul_terminated() {
        let v = unsafe { CStr::from_ptr(stabilis_version()) };
        assert_eq!(v.to_str().unwrap(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn analysis_range_clamps_to_the_file() {
        let with = |first_frame, last_frame| StabilisParams {
            smoothing_s: 0.5,
            max_zoom: 1.3,
            fps: 25.0,
            video_width: 3840.0,
            video_height: 2160.0,
            first_frame,
            last_frame,
            focal_length_mm: 0.0,
        };
        assert_eq!(analysis_range(&with(-1, -1), 876), 0..876);
        assert_eq!(analysis_range(&with(100, 298), 876), 100..299);
        assert_eq!(analysis_range(&with(100, -1), 876), 100..876);
        assert_eq!(analysis_range(&with(-1, 2000), 876), 0..876);
        assert_eq!(analysis_range(&with(500, 400), 876), 0..876);
    }

    #[test]
    #[expect(clippy::single_range_in_vec_init)]
    fn the_crop_is_chosen_for_the_used_frames_that_are_known() {
        let with = |first_frame, last_frame| StabilisParams {
            smoothing_s: 0.5,
            max_zoom: 1.3,
            fps: 25.0,
            video_width: 3840.0,
            video_height: 2160.0,
            first_frame,
            last_frame,
            focal_length_mm: 0.0,
        };
        let automatic = |recorded: &[(usize, usize)], used| {
            analysis_ranges(&with(-1, -1), 876, 13, recorded, used)
        };
        let recorded = [(300, 599), (700, 760)];
        let pieces = vec![287..613, 687..774];
        // the ranges file alone, the host alone, neither
        assert_eq!(
            automatic(&recorded, None),
            (pieces.clone(), Source::Timeline)
        );
        assert_eq!(
            automatic(&[], Some((100, 198))),
            (vec![87..212], Source::Clip)
        );
        assert_eq!(automatic(&[], None), (vec![0..876], Source::WholeFile));
        // a clip that the file has gets the crop of all pieces, also when the two differ by a little
        for used in [(700, 760), (698, 761), (400, 420), (287, 612)] {
            let chosen = automatic(&recorded, Some(used));
            assert_eq!(chosen, (pieces.clone(), Source::Timeline), "{used:?}");
        }
        // one that it does not have is added
        assert_eq!(
            automatic(&recorded, Some((620, 760))),
            (vec![287..774], Source::Timeline)
        );
        assert_eq!(
            automatic(&recorded, Some((0, 20))),
            (vec![0..34, 287..613, 687..774], Source::Timeline)
        );
        // an entry of another version of the file, which was longer
        assert_eq!(
            automatic(&[(900, 950)], Some((100, 198))),
            (vec![87..212], Source::Clip)
        );
        // a range that was set wins
        for (first, last, expected) in [(0, -1, 0..876), (100, 200, 100..201)] {
            assert_eq!(
                analysis_ranges(&with(first, last), 876, 13, &recorded, Some((620, 760))),
                (vec![expected], Source::Set)
            );
        }
    }

    #[test]
    fn a_piece_gets_the_plan_of_the_whole_file_only_if_that_is_as_good() {
        let plan = |zoom, reduced| Plan {
            views: Vec::new(),
            focals: Vec::new(),
            zoom,
            reduced,
        };
        assert!(is_as_good(&plan(1.05, 0.0), &plan(1.045, 0.0)));
        assert!(!is_as_good(&plan(1.05, 0.0), &plan(1.03, 0.0)));
        // Both at the limit: a jolt outside the piece would cost it steadiness
        assert!(!is_as_good(&plan(1.3, 0.02), &plan(1.295, 0.0)));
        assert!(!is_as_good(&plan(1.3, 0.02), &plan(1.3, 0.1)));
    }

    #[test]
    fn a_clip_that_the_ranges_file_does_not_have_is_recognized() {
        let shown = |src_frame| StabilisUse {
            time: 50.0,
            first: 0.0,
            last: 99.0,
            start: 0.0,
            end: 999.0,
            src_frame,
        };
        let recorded = [(300, 599), (700, 760)];
        for (frame, unknown) in [
            (300, false),
            (290, false),
            (286, true),
            (650, true),
            (773, false),
        ] {
            let answer = is_unknown_to(&recorded, &shown(frame), 13);
            assert_eq!(answer, unknown, "{frame}");
        }
        // Without a frame from the host nothing can be said
        assert!(!is_unknown_to(&recorded, &shown(-1), 13));
    }

    #[test]
    fn open_reports_errors_without_panicking() {
        let params = StabilisParams {
            smoothing_s: 0.5,
            max_zoom: 1.3,
            fps: 25.0,
            video_width: 3840.0,
            video_height: 2160.0,
            first_frame: -1,
            last_frame: -1,
            focal_length_mm: 0.0,
        };
        let path = CString::new("/nonexistent/clip.mp4").unwrap();
        let h = unsafe { stabilis_open(path.as_ptr(), &params, std::ptr::null()) };
        assert!(h.is_null());
        let err = unsafe { CStr::from_ptr(stabilis_last_error()) }.to_string_lossy();
        assert!(err.contains("cannot be found"), "{err}");
        assert_eq!(stabilis_last_error_code(), STABILIS_ERROR_FILE);
    }

    #[test]
    fn a_panic_leaves_its_message_and_place_in_the_error() {
        let failed = |f: fn() -> Result<bool, Error>| {
            assert!(!guarded(false, f));
            let error = unsafe { CStr::from_ptr(stabilis_last_error()) };
            error.to_str().unwrap().to_owned()
        };
        let here = failed(|| panic!("a table\nof {} entries", 81));
        assert!(here.contains("attach the log"), "{here}");
        assert!(here.contains(file!()), "{here}");
        assert!(here.contains("a table of 81 entries"), "{here}");
        // As rayon does it: the hook runs on the worker, and not again on the caller
        let elsewhere = failed(|| {
            let worker = std::thread::spawn(|| panic!("on a worker"));
            std::panic::resume_unwind(worker.join().unwrap_err())
        });
        assert!(elsewhere.contains("on a worker"), "{elsewhere}");
        let long = failed(|| panic!("{}", "ż".repeat(5000)));
        assert!(long.chars().count() < 500);
    }

    #[test]
    fn a_clip_refused_for_memory_is_read_again_when_a_program_was_closed() {
        let gb = 1u64 << 30;
        let free = |total| Some(FreeMemory { ram: gb, total });
        let at = Instant::now();
        let refused = Refused {
            error: ReadError::Memory(free(gb / 2).unwrap()),
            at,
            free: free(4 * gb),
        };
        let after = |seconds, now| refused.try_again(at + Duration::from_secs(seconds), now);
        assert!(!after(3, free(4 * gb)));
        assert!(!after(3600, free(4 * gb + gb / 2)));
        assert!(!after(3, free(6 * gb)));
        assert!(after(30, free(5 * gb)));
        let e = Error::from(refused.error.clone());
        assert_eq!(e.code, STABILIS_ERROR_FILE); // so that the plugin asks again
        assert!(e.text.contains("memory"), "{}", e.text);
    }

    #[test]
    fn settings_are_brought_into_range() {
        let params = StabilisParams {
            smoothing_s: f64::NAN,
            max_zoom: 50.0,
            fps: f64::INFINITY,
            video_width: 3840.0,
            video_height: 2160.0,
            first_frame: -1,
            last_frame: -1,
            focal_length_mm: -3.0,
        };
        let p = params.checked().unwrap();
        assert_eq!(
            (p.smoothing_s, p.max_zoom, p.fps, p.focal_length_mm),
            (0.5, 3.0, 0.0, 0.0)
        );
        for (video_width, video_height) in [(0.0, 2160.0), (3840.0, f64::NAN), (1e9, 1e9)] {
            let odd = StabilisParams {
                video_width,
                video_height,
                ..params
            };
            assert!(odd.checked().is_err());
        }
    }

    #[test]
    fn a_picture_of_another_shape_is_refused_with_its_own_code() {
        let params = |video_width, video_height| StabilisParams {
            smoothing_s: 0.5,
            max_zoom: 1.3,
            fps: 25.0,
            video_width,
            video_height,
            first_frame: -1,
            last_frame: -1,
            focal_length_mm: 0.0,
        };
        let clip = Some(16.0 / 9.0);
        assert!(check_shape(clip, &params(1920.0, 1080.0)).is_ok());
        assert!(check_shape(None, &params(1080.0, 1920.0)).is_ok());
        let e = check_shape(clip, &params(1080.0, 1920.0)).unwrap_err();
        assert_eq!(e.code, STABILIS_ERROR_SHAPE);
    }

    #[test]
    fn the_recorded_focal_length_is_known_once_a_file_was_read() {
        let recorded = |path: &str| {
            let path = CString::new(path).unwrap();
            let text = unsafe { stabilis_recorded_focal_length(path.as_ptr()) };
            (!text.is_null()).then(|| {
                unsafe { CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned()
            })
        };
        let path = std::env::temp_dir().join(format!("stabilis-focal-{}", std::process::id()));
        std::fs::write(&path, "clip").unwrap();
        let name = path.to_str().unwrap();
        assert_eq!(recorded(name), None);
        let read = |focal_length: Option<&str>| {
            let known = Known {
                aspect: None,
                focal_length: focal_length.map(str::to_owned),
            };
            remember(&FileId::of(name).unwrap(), &known);
        };
        read(None);
        assert_eq!(recorded(name).as_deref(), Some(""));
        read(Some("20–25 mm"));
        assert_eq!(recorded(name).as_deref(), Some("20–25 mm"));
        std::fs::write(&path, "another clip").unwrap(); // the next card's C0001.MP4
        assert_eq!(recorded(name), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(recorded(name), None);
    }
}
