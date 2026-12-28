// SPDX-License-Identifier: GPL-3.0-or-later
// See harness_metal.h.

#include "harness_metal.h"

#import <Metal/Metal.h>

#include <chrono>
#include <cstring>

double render_on_metal(const std::vector<float>& in, std::vector<float>& out,
                       const std::function<void(void* src, void* dst, void* queue)>& render) {
    @autoreleasepool {
        static const id<MTLDevice> device = MTLCreateSystemDefaultDevice();
        static const id<MTLCommandQueue> queue = [device newCommandQueue];
        const size_t bytes = in.size() * sizeof(float);
        id<MTLBuffer> src = [device newBufferWithBytes:in.data() length:bytes options:MTLResourceStorageModeShared];
        id<MTLBuffer> dst = [device newBufferWithBytes:out.data() length:bytes options:MTLResourceStorageModeShared];
        const auto start = std::chrono::steady_clock::now();
        render((__bridge void*)src, (__bridge void*)dst, (__bridge void*)queue);
        id<MTLCommandBuffer> fence = [queue commandBuffer];
        [fence commit];
        [fence waitUntilCompleted];
        const std::chrono::duration<double> seconds = std::chrono::steady_clock::now() - start;
        memcpy(out.data(), dst.contents, bytes);
        return seconds.count();
    }
}
