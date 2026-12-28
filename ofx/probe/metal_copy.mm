// SPDX-License-Identifier: GPL-3.0-or-later
// GPU pass-through for the probe: copies the source buffer into the output
// buffer on Resolve's own command queue. Compiled with ARC; the host's queue
// and buffers are only borrowed (__bridge), never retained or released, and
// the command buffer is committed without waiting.

#import <Metal/Metal.h>

extern "C" bool probe_metal_copy(void* queue_ptr, void* src_ptr, void* dst_ptr, size_t src_offset, size_t dst_offset,
                                 size_t src_row_bytes, size_t dst_row_bytes, size_t row_length, size_t rows) {
    id<MTLCommandQueue> queue = (__bridge id<MTLCommandQueue>)queue_ptr;
    id<MTLBuffer> src = (__bridge id<MTLBuffer>)src_ptr;
    id<MTLBuffer> dst = (__bridge id<MTLBuffer>)dst_ptr;
    if (!queue || !src || !dst || rows == 0) return false;
    if (src_offset + (rows - 1) * src_row_bytes + row_length > src.length) return false;
    if (dst_offset + (rows - 1) * dst_row_bytes + row_length > dst.length) return false;

    id<MTLCommandBuffer> commands = [queue commandBuffer];
    commands.label = @"Stabilis probe copy";
    id<MTLBlitCommandEncoder> blit = [commands blitCommandEncoder];
    [blit fillBuffer:dst range:NSMakeRange(0, dst.length) value:0];
    if (src_row_bytes == dst_row_bytes && src_row_bytes == row_length) {
        [blit copyFromBuffer:src sourceOffset:src_offset toBuffer:dst destinationOffset:dst_offset size:row_length * rows];
    } else {
        for (size_t r = 0; r < rows; ++r) {
            [blit copyFromBuffer:src
                     sourceOffset:src_offset + r * src_row_bytes
                         toBuffer:dst
                destinationOffset:dst_offset + r * dst_row_bytes
                             size:row_length];
        }
    }
    [blit endEncoding];
    [commands commit];
    return true;
}
