// SPDX-License-Identifier: GPL-3.0-or-later
RWByteAddressBuffer outputWords : register(u0);
#ifdef ARC_INDEXED
cbuffer DrawId : register(b0) { uint drawId; };
#endif
struct V { float4 p : SV_Position; };
float4 exitVertex(uint id : SV_VertexID) : SV_Position {
    return float4((id & 1) * 4.0 - 1.0, (id >> 1) * 4.0 - 1.0, 0.0, 1.0);
}
[outputtopology("triangle")]
[numthreads(1,1,1)]
void meshMain(out vertices V vert[3], out indices uint3 tri[1]) {
    SetMeshOutputCounts(3,1);
    vert[0].p = float4(-1,-1,0,1);
    vert[1].p = float4(0,1,0,1);
    vert[2].p = float4(1,-1,0,1);
    tri[0] = uint3(0,1,2);
    uint old;
    uint weight = 1;
#ifdef ARC_INDEXED
    // The root constant is uniform across the entire command. Each SRV
    // covers four words. The last slot is an explicitly null raw SRV.
    [unroll] for(uint j=0; j<7; j++) {
        ByteAddressBuffer source = ResourceDescriptorHeap[(drawId + j*5) & 15];
        weight += (j+1)*source.Load((j & 3)*4);
    }
#endif
    outputWords.InterlockedAdd(0, weight, old);
}
[numthreads(1,1,1)]
void fill() {
    uint groups = outputWords.Load(0);
    uint i = outputWords.Load(4);
    if (i < 62) outputWords.Store(8 + 4 * i, groups);
    outputWords.Store(4, i + 1);
    outputWords.Store(0, 0);
}
