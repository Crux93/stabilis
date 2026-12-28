// SPDX-License-Identifier: GPL-3.0-or-later
// Metal path of the warp (see warp.h for the computation). Compiled with ARC:
// Resolve's command queue and image buffers are only borrowed (__bridge),
// never retained or released, and the command buffer is committed without
// waiting. Pipelines are cached per GPU (registryID), not per queue. The host
// calls from threads of its own, so every function drains its autoreleased objects.

#import <Metal/Metal.h>

#include <algorithm>
#include <atomic>
#include <mutex>
#include <string>
#include <unordered_map>

#include "warp.h"

const char* kStabilisWarpMetalSource = R"MSL(
#include <metal_stdlib>
using namespace metal;

struct WarpParams {
    int width; int height; int src_row; int dst_row; int cols; int rows;
    float step; float ring; float scale_x; float scale_y; float full_height;
};

static void catmull_rom(float t, thread float w[4]) {
    float t2 = t * t, t3 = t2 * t;
    w[0] = -0.5f * t3 + t2 - 0.5f * t;
    w[1] = 1.5f * t3 - 2.5f * t2 + 1.0f;
    w[2] = -1.5f * t3 + 2.0f * t2 + 0.5f * t;
    w[3] = 0.5f * t3 - 0.5f * t2;
}

static float lanczos3(float x) {
    x = fabs(x);
    if (x < 1e-6f) return 1.0f;
    if (x >= 3.0f) return 0.0f;
    float px = M_PI_F * x;
    return 3.0f * sin(px) * sin(px / 3.0f) / (px * px);
}

kernel void stabilis_warp(device const float4* src [[buffer(0)]],
                          device float4* dst [[buffer(1)]],
                          device const float2* map [[buffer(2)]],
                          constant WarpParams& p [[buffer(3)]],
                          uint2 gid [[thread_position_in_grid]]) {
    if ((int)gid.x >= p.width || (int)gid.y >= p.height) return;
    float x_full = ((float)gid.x + 0.5f) / p.scale_x;
    float y_full = p.full_height - ((float)gid.y + 0.5f) / p.scale_y;
    float gx = (x_full - 0.5f * p.step) / p.step + p.ring;
    float gy = (y_full - 0.5f * p.step) / p.step + p.ring;
    float fx = floor(gx), fy = floor(gy);
    float wx[4], wy[4];
    catmull_rom(gx - fx, wx);
    catmull_rom(gy - fy, wy);
    float2 q = float2(0.0f);
    for (int j = 0; j < 4; ++j) {
        int r = clamp((int)fy + j - 1, 0, p.rows - 1);
        for (int i = 0; i < 4; ++i) {
            int c = clamp((int)fx + i - 1, 0, p.cols - 1);
            q += map[r * p.cols + c] * (wx[i] * wy[j]);
        }
    }
    float sx = q.x * p.scale_x - 0.5f;
    float sy = (p.full_height - q.y) * p.scale_y - 0.5f;
    float bx = floor(sx), by = floor(sy);
    float lx[6], ly[6], sum_x = 0.0f, sum_y = 0.0f;
    for (int k = 0; k < 6; ++k) {
        lx[k] = lanczos3(sx - (bx + k - 2));
        ly[k] = lanczos3(sy - (by + k - 2));
        sum_x += lx[k];
        sum_y += ly[k];
    }
    float4 acc = float4(0.0f);
    for (int j = 0; j < 6; ++j) {
        int r = clamp((int)by + j - 2, 0, p.height - 1);
        float4 row = float4(0.0f);
        for (int i = 0; i < 6; ++i) {
            int c = clamp((int)bx + i - 2, 0, p.width - 1);
            row += src[r * p.src_row + c] * lx[i];
        }
        acc += row * ly[j];
    }
    dst[gid.y * p.dst_row + gid.x] = acc / (sum_x * sum_y);
}
)MSL";

namespace {

// Never destroyed: a host may end the process while one of its threads still renders
std::mutex& g_mutex = *new std::mutex;
auto& g_pipelines = *new std::unordered_map<uint64_t, id<MTLComputePipelineState>>;

id<MTLComputePipelineState> pipeline_for(id<MTLDevice> device, const char** error) {
    std::lock_guard<std::mutex> lock(g_mutex);
    auto it = g_pipelines.find(device.registryID);
    if (it != g_pipelines.end()) return it->second;
    NSError* err = nil;
    id<MTLLibrary> library = [device newLibraryWithSource:@(kStabilisWarpMetalSource) options:nil error:&err];
    if (!library) {
        if (error) *error = "the Metal kernel does not compile";
        NSLog(@"Stabilis: %@", err);
        return nil;
    }
    id<MTLFunction> fn = [library newFunctionWithName:@"stabilis_warp"];
    id<MTLComputePipelineState> state = [device newComputePipelineStateWithFunction:fn error:&err];
    if (!state) {
        if (error) *error = "the Metal pipeline cannot be created";
        NSLog(@"Stabilis: %@", err);
        return nil;
    }
    g_pipelines[device.registryID] = state;
    return state;
}

}  // namespace

// The host never hears of an error on the GPU, because the frame is handed over
// before the work is done: put the first one of a session into the log.
static void commit(id<MTLCommandBuffer> commands) {
    [commands addCompletedHandler:^(id<MTLCommandBuffer> done) {
        static std::atomic<bool> logged{false};
        if (done.status != MTLCommandBufferStatusError || logged.exchange(true)) return;
        const std::string text = std::string("Metal: ") + done.label.UTF8String + " failed: " +
                                 (done.error.localizedDescription.UTF8String ?: "unknown error");
        stabilis::log_message(text.c_str());
    }];
    [commands commit];
}

extern "C" bool stabilis_metal_copy(void* queue_ptr, void* src_ptr, void* dst_ptr, size_t dst_size, size_t src_offset,
                                    size_t dst_offset, size_t src_row_bytes, size_t dst_row_bytes, size_t row,
                                    size_t rows) {
    @autoreleasepool {
        id<MTLCommandQueue> queue = (__bridge id<MTLCommandQueue>)queue_ptr;
        id<MTLBuffer> src = (__bridge id<MTLBuffer>)src_ptr;
        id<MTLBuffer> dst = (__bridge id<MTLBuffer>)dst_ptr;
        if (!queue || !src || !dst || dst.length < dst_size) return false;
        if (rows > 0 && (src.length < src_offset + (rows - 1) * src_row_bytes + row ||
                         dst.length < dst_offset + (rows - 1) * dst_row_bytes + row))
            return false;
        id<MTLCommandBuffer> commands = [queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [commands blitCommandEncoder];
        if (!blit) return false;
        commands.label = @"Stabilis pass-through";
        const bool whole = src_row_bytes == dst_row_bytes && src_offset == 0 && dst_offset == 0 &&
                           rows * dst_row_bytes == dst_size && src.length >= dst_size;
        if (whole) {
            [blit copyFromBuffer:src sourceOffset:0 toBuffer:dst destinationOffset:0 size:dst_size];
        } else {
            [blit fillBuffer:dst range:NSMakeRange(0, dst_size) value:0];
            for (size_t y = 0; y < rows; ++y)
                [blit copyFromBuffer:src
                         sourceOffset:src_offset + y * src_row_bytes
                             toBuffer:dst
                    destinationOffset:dst_offset + y * dst_row_bytes
                                 size:row];
        }
        [blit endEncoding];
        commit(commands);
        return true;
    }
}

// Command buffers of one queue run in commit order, so this lands on top of the copy or warp queued before it.
extern "C" bool stabilis_metal_overlay(void* queue_ptr, void* dst_ptr, size_t offset, size_t dst_row_bytes,
                                       const void* bytes, size_t row, size_t rows) {
    @autoreleasepool {
        id<MTLCommandQueue> queue = (__bridge id<MTLCommandQueue>)queue_ptr;
        id<MTLBuffer> dst = (__bridge id<MTLBuffer>)dst_ptr;
        if (!queue || !dst || !bytes || rows < 1) return false;
        if (dst.length < offset + (rows - 1) * dst_row_bytes + row) return false;
        id<MTLBuffer> from = [queue.device newBufferWithBytes:bytes
                                                       length:rows * row
                                                      options:MTLResourceStorageModeShared];
        id<MTLCommandBuffer> commands = [queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [commands blitCommandEncoder];
        if (!from || !blit) return false;
        commands.label = @"Stabilis banner";
        if (dst_row_bytes == row) {
            [blit copyFromBuffer:from sourceOffset:0 toBuffer:dst destinationOffset:offset size:rows * row];
        } else {
            for (size_t y = 0; y < rows; ++y)
                [blit copyFromBuffer:from
                         sourceOffset:y * row
                             toBuffer:dst
                    destinationOffset:offset + y * dst_row_bytes
                                 size:row];
        }
        [blit endEncoding];
        commit(commands);
        return true;
    }
}

extern "C" bool stabilis_metal_warp(void* queue_ptr, void* src_ptr, void* dst_ptr, const float* map, size_t map_floats,
                                    const WarpParams* params, const char** error) {
    @autoreleasepool {
        id<MTLCommandQueue> queue = (__bridge id<MTLCommandQueue>)queue_ptr;
        id<MTLBuffer> src = (__bridge id<MTLBuffer>)src_ptr;
        id<MTLBuffer> dst = (__bridge id<MTLBuffer>)dst_ptr;
        const auto fail = [error](const char* text) {
            if (error) *error = text;
            return false;
        };
        if (!queue || !src || !dst || !map || !params) return fail("missing Metal argument");
        const size_t src_needed = ((size_t)(params->height - 1) * params->src_row + params->width) * 16;
        const size_t dst_needed = ((size_t)(params->height - 1) * params->dst_row + params->width) * 16;
        if (src.length < src_needed || dst.length < dst_needed) return fail("image buffer smaller than the image");
        id<MTLComputePipelineState> state = pipeline_for(queue.device, error);
        if (!state) return false;
        id<MTLBuffer> map_buffer = [queue.device newBufferWithBytes:map
                                                             length:map_floats * sizeof(float)
                                                            options:MTLResourceStorageModeShared];
        id<MTLCommandBuffer> commands = [queue commandBuffer];
        id<MTLComputeCommandEncoder> encoder = [commands computeCommandEncoder];
        if (!map_buffer || !encoder) return fail("out of graphics memory");
        commands.label = @"Stabilis warp";
        [encoder setComputePipelineState:state];
        [encoder setBuffer:src offset:0 atIndex:0];
        [encoder setBuffer:dst offset:0 atIndex:1];
        [encoder setBuffer:map_buffer offset:0 atIndex:2];
        [encoder setBytes:params length:sizeof(WarpParams) atIndex:3];
        const NSUInteger group_width = state.threadExecutionWidth;
        const NSUInteger group_height =
            std::clamp<NSUInteger>(state.maxTotalThreadsPerThreadgroup / group_width, 1, 16);
        [encoder dispatchThreads:MTLSizeMake(params->width, params->height, 1)
            threadsPerThreadgroup:MTLSizeMake(group_width, group_height, 1)];
        [encoder endEncoding];
        commit(commands);
        return true;
    }
}
