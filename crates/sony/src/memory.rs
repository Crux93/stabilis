// SPDX-License-Identifier: GPL-3.0-or-later
//! Stops reading a long clip before the computer runs out of memory.
//!
//! telemetry-parser keeps the tags of every frame until the whole file is read: about 0.1 MB per
//! frame, so 9 GB for an hour at 25p. An allocation that fails ends the whole program, which for
//! the plugin is Resolve. Windows refuses memory beyond RAM and page file, the Linux kernel ends a
//! program. macOS makes room by itself, so nothing is asked and nothing refused there.

use std::cell::Cell;
use std::time::Duration;

/// Memory that programs can still get, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreeMemory {
    pub ram: u64,
    /// With the page file (Windows) or the swap space (Linux).
    pub total: u64,
}

/// Calls between two looks at the free memory. The parser calls once per frame of an MP4 file,
/// which makes about 50 MB, and once per item of an MXF file, which has many for a frame.
const INTERVAL: usize = 500;
/// Left for everything else, Resolve's pictures above all. Not more: Windows starts to enlarge
/// its page file when a tenth of RAM and page file is left, 1.6 GB on a computer with 16 GB.
const RESERVE: u64 = 1 << 30;
/// What may be read while the RAM is full and other memory goes to the disk instead: 40 seconds
/// for a disk that writes 100 MB per second. Beyond that the computer is busy with nothing else
/// for minutes.
const MAX_SWAPPED: u64 = 4 << 30;

/// What the parser loads of a file of this size before it calls for the first time: twice the
/// start and twice the end (`read_beginning_and_end` in telemetry-parser).
fn loaded_at_start(file_size: u64) -> u64 {
    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    match file_size {
        size if size > 100 * GB => 2000 * MB,
        size if size > 60 * GB => 880 * MB,
        size if size > 30 * GB => 720 * MB,
        size if size > 5 * GB => 200 * MB,
        _ => 0, // little beside the reserve
    }
}

/// Watches the free memory while a file is read.
#[derive(Default)]
pub(crate) struct Watch {
    calls: Cell<usize>,
    /// The most that was free since the RAM is full.
    total_when_full: Cell<u64>,
    /// What was left when it became too little.
    pub left: Cell<Option<FreeMemory>>,
}

impl Watch {
    /// Whether there is memory to start with a file of this size.
    pub fn enough_to_start(&self, file_size: u64, free: impl Fn() -> Option<FreeMemory>) -> bool {
        self.look(RESERVE + loaded_at_start(file_size), free)
    }

    /// Whether there is memory for more; to be called for every sample.
    pub fn enough(&self, free: impl Fn() -> Option<FreeMemory>) -> bool {
        self.calls.set(self.calls.get() + 1);
        !self.calls.get().is_multiple_of(INTERVAL) || self.look(RESERVE, free)
    }

    fn look(&self, needed: u64, free: impl Fn() -> Option<FreeMemory>) -> bool {
        let Some(mut now) = free() else { return true };
        if now.total < needed {
            // The page file may be growing at this moment
            std::thread::sleep(Duration::from_secs(1));
            now = free().unwrap_or(now);
        }
        if now.ram < RESERVE {
            self.total_when_full
                .set(self.total_when_full.get().max(now.total));
        }
        let swapped = self.total_when_full.get().saturating_sub(now.total);
        let enough = now.total >= needed && swapped <= MAX_SWAPPED;
        if !enough {
            self.left.set(Some(now));
        }
        enough
    }
}

/// `None` on macOS and when the system does not say.
#[cfg(windows)]
pub fn free_memory() -> Option<FreeMemory> {
    /// MEMORYSTATUSEX; the system fills it in.
    #[repr(C)]
    #[derive(Default)]
    struct Status {
        length: u32,
        load: u32,
        /// RAM, RAM and page file, address space: each as total and available
        bytes: [u64; 6],
        reserved: u64,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }
    let mut status = Status {
        length: size_of::<Status>() as u32,
        ..Status::default()
    };
    let known = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    known.then_some(FreeMemory {
        ram: status.bytes[1],
        total: status.bytes[3],
    })
}

/// `None` on macOS and when the system does not say.
#[cfg(target_os = "linux")]
pub fn free_memory() -> Option<FreeMemory> {
    from_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

/// `None` on macOS and when the system does not say.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn free_memory() -> Option<FreeMemory> {
    None
}

#[cfg(any(test, target_os = "linux"))]
fn from_meminfo(text: &str) -> Option<FreeMemory> {
    let bytes = |name: &str| -> Option<u64> {
        let value = text.lines().find_map(|line| line.strip_prefix(name))?;
        let kb: u64 = value.trim().strip_suffix("kB")?.trim().parse().ok()?;
        Some(kb * 1024)
    };
    let ram = bytes("MemAvailable:")?;
    Some(FreeMemory {
        ram,
        total: ram + bytes("SwapFree:").unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    /// How many samples of a long clip are read when this much memory is free all the time.
    fn read(ram: u64, total: u64) -> usize {
        let watch = Watch::default();
        let samples = (0..200_000).take_while(|_| watch.enough(|| Some(FreeMemory { ram, total })));
        samples.count()
    }

    #[test]
    fn a_clip_is_read_as_long_as_there_is_memory() {
        assert_eq!(read(8 * GB, 16 * GB), 200_000);
        assert!(read(GB / 2, GB / 2) < INTERVAL);
        // Address space promised to others can run out while RAM is free
        assert!(read(4 * GB, GB / 2) < INTERVAL);
        let watch = Watch::default();
        assert!((0..200_000).all(|_| watch.enough(|| None)));
    }

    /// How many times the parser calls while the RAM is full and every call takes `bytes` of a
    /// large page file.
    fn read_with_full_ram(bytes: u64) -> u64 {
        let watch = Watch::default();
        let calls = (0..1_000_000).take_while(|i| {
            let total = 60 * GB - i * bytes;
            watch.enough(|| Some(FreeMemory { ram: GB / 2, total }))
        });
        calls.count() as u64
    }

    #[test]
    fn a_full_ram_does_not_stop_a_clip_of_half_an_hour_at_once() {
        for bytes in [100 << 10, 7 << 10] {
            // a frame of MP4, an item of MXF
            let swapped = read_with_full_ram(bytes) * bytes;
            assert!((MAX_SWAPPED..MAX_SWAPPED + (200 << 20)).contains(&swapped));
        }
        // What was used while there was RAM does not count
        let watch = Watch::default();
        let ram = |i: u64| (12 * GB).saturating_sub(i * (100 << 10));
        let free = |i| FreeMemory {
            ram: ram(i),
            total: ram(i) + 8 * GB,
        };
        assert!((0..120_000).all(|i| watch.enough(|| Some(free(i)))));
    }

    #[test]
    fn a_very_large_file_needs_more_to_start() {
        let start = |size, total| {
            let free = FreeMemory { ram: total, total };
            Watch::default().enough_to_start(size, || Some(free))
        };
        assert!(start(GB, 3 * GB / 2) && start(20 * GB, 3 * GB / 2));
        assert!(!start(120 * GB, 2 * GB) && start(120 * GB, 3 * GB));
        assert!(!start(GB, GB / 2));
    }

    #[test]
    fn a_page_file_that_grows_in_time_is_waited_for() {
        let asked = Cell::new(0);
        let watch = Watch::default();
        let free = || {
            asked.set(asked.get() + 1);
            Some(FreeMemory {
                ram: 2 * GB,
                total: [GB / 2, 3 * GB][usize::from(asked.get() > 1)],
            })
        };
        assert!((0..INTERVAL).all(|_| watch.enough(free)));
        assert_eq!(asked.get(), 2);
    }

    #[test]
    fn the_numbers_of_linux_are_read() {
        let text = "MemTotal:       16303428 kB\nMemFree:          301936 kB\n\
                    MemAvailable:    8000000 kB\nSwapTotal:       2097148 kB\n\
                    SwapFree:        1000000 kB\n";
        let ram = 8_000_000 * 1024;
        let total = ram + 1_000_000 * 1024;
        assert_eq!(from_meminfo(text), Some(FreeMemory { ram, total }));
        assert_eq!(from_meminfo("MemFree: 301936 kB"), None);
    }

    #[test]
    fn this_computer_says_how_much_is_free() {
        let free = free_memory();
        if cfg!(any(windows, target_os = "linux")) {
            let plausible = (1 << 20)..(1 << 45);
            let free = free.unwrap();
            assert!(plausible.contains(&free.ram), "{free:?}");
            assert!(plausible.contains(&free.total), "{free:?}");
        } else {
            assert_eq!(free, None);
        }
    }
}
