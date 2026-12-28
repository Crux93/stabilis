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

/// Samples between two looks at the free memory, about 50 MB.
const INTERVAL: usize = 500;
/// Left for everything else, Resolve's pictures above all. Not more: Windows starts to enlarge
/// its page file when a tenth of RAM and page file is left, 1.6 GB on a computer with 16 GB.
const RESERVE: u64 = 1 << 30;
/// Samples that may be read while the RAM is full and other memory goes to the disk instead: about
/// 4 GB, or 40 seconds for a disk that writes 100 MB per second. Beyond that the computer is busy
/// with nothing else for minutes.
const MAX_SWAPPED: usize = 40_000;

/// Watches the free memory while a file is read.
#[derive(Default)]
pub(crate) struct Watch {
    samples: Cell<usize>,
    swapped: Cell<usize>,
    /// What was left when it became too little.
    pub left: Cell<Option<FreeMemory>>,
}

impl Watch {
    /// Whether there is memory for more; to be called for every sample.
    pub fn enough(&self, free: impl Fn() -> Option<FreeMemory>) -> bool {
        self.samples.set(self.samples.get() + 1);
        if !self.samples.get().is_multiple_of(INTERVAL) {
            return true;
        }
        let Some(mut now) = free() else { return true };
        if now.total < RESERVE {
            // The page file may be growing at this moment
            std::thread::sleep(Duration::from_secs(1));
            now = free().unwrap_or(now);
        }
        if now.ram < RESERVE {
            self.swapped.set(self.swapped.get() + INTERVAL);
        }
        let enough = now.total >= RESERVE && self.swapped.get() <= MAX_SWAPPED;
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

    #[test]
    fn a_full_ram_does_not_stop_a_clip_of_half_an_hour_at_once() {
        let samples = read(GB / 2, 30 * GB);
        assert!((MAX_SWAPPED..=MAX_SWAPPED + INTERVAL).contains(&samples));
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
