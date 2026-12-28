// SPDX-License-Identifier: GPL-3.0-or-later
// See platform.h.

#include "platform.h"

#include <algorithm>
#include <cstdlib>
#include <cstring>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#else
#include <sys/stat.h>
#endif

#if defined(__APPLE__)
#include <dispatch/dispatch.h>
#include <sys/sysctl.h>
#else
#include <atomic>
#include <system_error>
#include <thread>
#include <vector>
#endif

namespace stabilis::platform {

namespace {

#if defined(__aarch64__) || defined(_M_ARM64)
[[maybe_unused]] constexpr const char* kProcessor = "ARM64";
#else
[[maybe_unused]] constexpr const char* kProcessor = "x86-64";
#endif

#if defined(_WIN32)

std::wstring wide(const std::string& text) {
    const int size = MultiByteToWideChar(CP_UTF8, 0, text.data(), (int)text.size(), nullptr, 0);
    std::wstring out((size_t)std::max(size, 0), L'\0');
    if (size > 0) MultiByteToWideChar(CP_UTF8, 0, text.data(), (int)text.size(), out.data(), size);
    return out;
}

std::string utf8(const std::wstring& text) {
    const int size = WideCharToMultiByte(CP_UTF8, 0, text.data(), (int)text.size(), nullptr, 0, nullptr, nullptr);
    std::string out((size_t)std::max(size, 0), '\0');
    if (size > 0) WideCharToMultiByte(CP_UTF8, 0, text.data(), (int)text.size(), out.data(), size, nullptr, nullptr);
    return out;
}

std::string environment(const wchar_t* name) {
    const DWORD size = GetEnvironmentVariableW(name, nullptr, 0);
    if (size == 0) return {};
    std::wstring value(size, L'\0');
    value.resize(GetEnvironmentVariableW(name, value.data(), size));
    return utf8(value);
}

#else

std::string home() {
    const char* folder = getenv("HOME");
    return folder ? folder : "";
}

#endif

void make_folder(const std::string& path) {
#if defined(_WIN32)
    CreateDirectoryW(wide(path).c_str(), nullptr);
#else
    mkdir(path.c_str(), 0755);
#endif
}

}  // namespace

void stay_loaded() {
#if defined(_WIN32)
    HMODULE module = nullptr;
    GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN | GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                       reinterpret_cast<LPCWSTR>(&stay_loaded), &module);
#endif
    // Linux: the linker flag -z nodelete does it. On macOS nothing is done.
}

std::string log_folder() {
#if defined(__APPLE__)
    const std::string base = home(), parts[] = {"/Library", "/Logs", "/Stabilis"};
#elif defined(_WIN32)
    const std::string base = environment(L"LOCALAPPDATA"), parts[] = {"\\Stabilis", "\\Logs"};
#else
    const std::string base = home(), parts[] = {"/.local", "/share", "/Stabilis", "/Logs"};
#endif
    if (base.empty()) return {};
    std::string folder = base;
    for (const std::string& part : parts) make_folder(folder += part);
    return folder;
}

std::string system_name() {
#if defined(__APPLE__)
    char version[64] = "?";
    size_t size = sizeof version;
    sysctlbyname("kern.osproductversion", version, &size, nullptr, 0);
#if defined(__arm64__)
    return std::string("macOS ") + version + ", Apple silicon";
#else
    return std::string("macOS ") + version + ", Intel";
#endif
#elif defined(_WIN32)
    // GetVersionEx tells programs without a manifest an old version; the kernel's own answer is right
    using RtlGetVersion = LONG(WINAPI*)(OSVERSIONINFOW*);
    std::string version = "?";
    if (const HMODULE ntdll = GetModuleHandleW(L"ntdll.dll")) {
        OSVERSIONINFOW info{};
        info.dwOSVersionInfoSize = sizeof info;
        const auto get = reinterpret_cast<RtlGetVersion>(reinterpret_cast<void*>(GetProcAddress(ntdll, "RtlGetVersion")));
        if (get && get(&info) == 0)
            version = std::to_string(info.dwMajorVersion) + "." + std::to_string(info.dwMinorVersion) + "." +
                      std::to_string(info.dwBuildNumber);
    }
    return "Windows " + version + ", " + kProcessor;
#else
    std::string name = "Linux";
    if (FILE* file = fopen("/etc/os-release", "r")) {
        char line[256];
        while (fgets(line, sizeof line, file)) {
            if (strncmp(line, "PRETTY_NAME=", 12) != 0) continue;
            name = line + 12;
            name.erase(std::remove_if(name.begin(), name.end(), [](char c) { return c == '"' || c == '\n'; }), name.end());
        }
        fclose(file);
    }
    return name + ", " + kProcessor;
#endif
}

FileStamp file_stamp(const std::string& path) {
    FileStamp stamp;
#if defined(_WIN32)
    WIN32_FILE_ATTRIBUTE_DATA data{};
    if (!GetFileAttributesExW(wide(path).c_str(), GetFileExInfoStandard, &data)) return stamp;
    stamp.there = true;
    stamp.size = ((long long)data.nFileSizeHigh << 32) | data.nFileSizeLow;
    stamp.modified_ns =
        (((long long)data.ftLastWriteTime.dwHighDateTime << 32) | data.ftLastWriteTime.dwLowDateTime) * 100;
#else
    struct stat st {};
    if (stat(path.c_str(), &st) != 0) return stamp;
    stamp.there = true;
    stamp.size = (long long)st.st_size;
#if defined(__APPLE__)
    const timespec& modified = st.st_mtimespec;
#else
    const timespec& modified = st.st_mtim;
#endif
    stamp.modified_ns = (long long)modified.tv_sec * 1000000000LL + modified.tv_nsec;
#endif
    return stamp;
}

FILE* open_file(const std::string& path, const char* mode) {
#if defined(_WIN32)
    return _wfopen(wide(path).c_str(), wide(mode).c_str());
#else
    return fopen(path.c_str(), mode);
#endif
}

bool move_file(const std::string& from, const std::string& to) {
#if defined(_WIN32)
    return MoveFileExW(wide(from).c_str(), wide(to).c_str(), MOVEFILE_REPLACE_EXISTING) != 0;
#else
    return rename(from.c_str(), to.c_str()) == 0;
#endif
}

bool local_time(time_t time, tm* out) {
#if defined(_WIN32)
    return localtime_s(out, &time) == 0;
#else
    return localtime_r(&time, out) != nullptr;
#endif
}

void parallel_rows(int rows, const std::function<void(int first, int end)>& work) {
    if (rows < 1) return;
    constexpr int kChunk = 8;
    const int chunks = (rows + kChunk - 1) / kChunk;
    const auto chunk = [&](int n) { work(n * kChunk, std::min(rows, (n + 1) * kChunk)); };
#if defined(__APPLE__)
    const auto* run = &chunk;
    dispatch_apply((size_t)chunks, dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^(size_t n) {
        (*run)((int)n);
    });
#else
    // Threads of this call only: none may be left when the host unloads the plugin
    std::atomic<int> next{0};
    const auto take = [&] {
        for (int n; (n = next.fetch_add(1)) < chunks;) chunk(n);
    };
    const int helpers = std::min((int)std::thread::hardware_concurrency(), chunks) - 1;
    std::vector<std::thread> threads;
    try {
        threads.reserve((size_t)std::max(helpers, 0));
        for (int i = 0; i < helpers; ++i) threads.emplace_back(take);
    } catch (const std::exception&) {
        // No more threads to be had: those there are, and this one, do the work
    }
    take();
    for (std::thread& thread : threads) thread.join();
#endif
}

}  // namespace stabilis::platform
