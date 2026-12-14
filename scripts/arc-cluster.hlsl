// SPDX-License-Identifier: GPL-3.0-or-later
// Reconstruct only the observed indexing pattern, with synthetic values.
// Each threadgroup covers two 32x32 blocks on each axis, at 8x8 granularity.
RWByteAddressBuffer output : register(u0);
[numthreads(8,8,1)]
void main(uint3 tid: SV_DispatchThreadID) {
    if (tid.y>=68 || tid.x>=120) return;
    uint tile=(tid.x>>2)*17+(tid.y>>2);
    uint local=(tid.x&3)*4+(tid.y&3);
#if defined(FLOAT4_VARIANT)
    Buffer<float4> grid=ResourceDescriptorHeap[0];
#elif defined(UINT4_VARIANT)
    Buffer<uint4> grid=ResourceDescriptorHeap[0];
#else
    Buffer<uint> grid=ResourceDescriptorHeap[0];
#endif
    [unroll] for(uint halfId=0; halfId<2; ++halfId) {
        uint base=(tile*32+local+halfId*16)*13;
        [loop] for(uint i=0; i<13; ++i) {
            uint at=base+i;
            output.Store(at*4,asuint(grid.Load(at).x));
        }
    }
}
