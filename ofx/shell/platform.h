// SPDX-License-Identifier: GPL-3.0-or-later
// What differs between macOS, Windows and Linux, in one place. Paths are UTF-8 everywhere.
//
// Files of Stabilis, also used by the engine (crates/ffi/src/ranges.rs), the menu scripts and
// the workflow integration:
//            timeline ranges                                    log
//   macOS    ~/Library/Application Support/Stabilis/ranges.json ~/Library/Logs/Stabilis/stabilis.log
//   Windows  %LOCALAPPDATA%\Stabilis\ranges.json                %LOCALAPPDATA%\Stabilis\Logs\stabilis.log
//   Linux    ~/.local/share/Stabilis/ranges.json                ~/.local/share/Stabilis/Logs/stabilis.log

#pragma once

#include <cstdio>
#include <ctime>
#include <functional>
#include <string>

#if defined(_WIN32)
#define STABILIS_EXPORT extern "C" __declspec(dllexport)
#else
#define STABILIS_EXPORT extern "C" __attribute__((visibility("default")))
#endif

namespace stabilis::platform {

// Keeps the plugin's code in memory until the process ends. The engine's worker threads never end,
// and a host that unloads the plugin would leave them running in code that is gone.
void stay_loaded();

// Folder of the log, made if it is missing. Empty if the system names no home folder.
std::string log_folder();

// For the log: "macOS 27.2, Apple silicon", "Windows 10.0.26100, x86-64", "Rocky Linux 8.10, x86-64".
std::string system_name();

struct FileStamp {
    bool there = false;
    long long size = -1;
    long long modified_ns = 0;  // only to notice that the file is another one
};
FileStamp file_stamp(const std::string& path);

FILE* open_file(const std::string& path, const char* mode);

// Renames a file and replaces one that is already there.
bool move_file(const std::string& from, const std::string& to);

bool local_time(time_t time, tm* out);

// Splits rows 0…rows−1 over all cores; `work(first, end)` is called from several threads at once
// and must not throw. Returns when every row is done.
void parallel_rows(int rows, const std::function<void(int first, int end)>& work);

}  // namespace stabilis::platform
