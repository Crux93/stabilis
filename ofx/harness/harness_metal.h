// SPDX-License-Identifier: GPL-3.0-or-later
// The Metal part of the harness. Only the macOS build (build.sh) has it and defines HARNESS_METAL.

#pragma once

#include <functional>
#include <vector>

// Plays the host on the Metal path: puts `in` and `out` into buffers, lets `render` call the plugin
// with them and with a command queue, waits until the queue is done and copies the result to `out`.
// Returns the seconds from the call of `render` until the queue was done.
double render_on_metal(const std::vector<float>& in, std::vector<float>& out,
                       const std::function<void(void* src, void* dst, void* queue)>& render);
