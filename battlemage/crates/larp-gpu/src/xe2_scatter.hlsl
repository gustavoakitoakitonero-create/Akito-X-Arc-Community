// SPDX-License-Identifier: GPL-3.0-or-later
// Akito Xe2. Inspired by VODKA RC.3's HeapScatter. Group per disjoint region.
// Count is in bytes, offsets and lengths are validated by the CPU.
// No writes to padding. Unsupported batches stay on the normal copy queue.
ByteAddressBuffer inputBytes : register(t0);
ByteAddressBuffer regions : register(t1);
RWByteAddressBuffer outputBytes : register(u0);
#ifndef GROUP_WIDTH
#define GROUP_WIDTH 64
#endif
[numthreads(GROUP_WIDTH,1,1)]
void main(uint3 id:SV_GroupID, uint lane:SV_GroupIndex) {
    uint3 span = regions.Load3(id.x * 16u);
    uint k = lane * 4u;
#if AKITO_WIDE
    if (((span.x | span.y) & 15u) == 0u) {
        uint n = span.z & ~15u;
        for (uint j = lane*16u; j < n; j += GROUP_WIDTH*16u)
            outputBytes.Store4(span.y+j,inputBytes.Load4(span.x+j));
        k += n;
    }
#endif
    for (; k < span.z; k += GROUP_WIDTH*4u)
        outputBytes.Store(span.y+k,inputBytes.Load(span.x+k));
}
