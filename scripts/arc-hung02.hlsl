// SPDX-License-Identifier: GPL-3.0-or-later
// Each pixel checks a distinct write. No title assets, interpolation or display.
RWByteAddressBuffer dst : register(u0);
ByteAddressBuffer src : register(t0);
[numthreads(64,1,1)]
void fill(uint3 t:SV_DispatchThreadID) {
    dst.Store(4*t.x, (t.x+1) ^ 0x13570000u);
}
// Valid cross-lane communication. Reverse the bytes twice, on different threads.
groupshared uint scratch[64];
uint reverseBytes(uint x) {
    return (x >> 24) | ((x >> 8) & 0xff00u) | ((x << 8) & 0xff0000u) | (x << 24);
}
[numthreads(64,1,1)]
void permute(uint3 t:SV_DispatchThreadID, uint lane:SV_GroupIndex) {
    scratch[lane]=reverseBytes((t.x+1)^0x13570000u);
    GroupMemoryBarrierWithGroupSync();
    dst.Store(4*(t.x^33u),reverseBytes(scratch[lane^33u]));
}
[numthreads(64,1,1)]
void lds(uint3 t:SV_DispatchThreadID, uint lane:SV_GroupIndex) {
    scratch[lane]=(t.x+1)^0x13570000u;
    GroupMemoryBarrierWithGroupSync();
    dst.Store(4*(t.x^33u),scratch[lane^33u]);
}
[numthreads(64,1,1)]
void swap4(uint3 t:SV_DispatchThreadID) {
    dst.Store(4*t.x,reverseBytes((t.x+1)^0x13570000u));
}
[numthreads(64,1,1)]
void swapbytes(uint3 t:SV_DispatchThreadID) {
    uint x=(t.x+1)^0x13570000u;
    uint result=0;
    [unroll] for(uint i=0;i<4;i++)result|=((x >> (24-i*8))&255u) << (8*i);
    dst.Store(4*t.x,result);
}
// Separate byte swaps in 16-bit halves from the halfword rotation.
uint halves(uint x) {
    uint halvesSwapped=(x>>16)|(x<<16);
    return ((halvesSwapped&0x00FF00FFu)<<8) | ((halvesSwapped&0xFF00FF00u)>>8);
}
[numthreads(64,1,1)]
void swap16(uint3 t:SV_DispatchThreadID) {
    dst.Store(4*t.x,halves((t.x+1)^0x13570000u));
}
[numthreads(64,1,1)]
void swaplds(uint3 t:SV_DispatchThreadID, uint lane:SV_GroupIndex) {
    scratch[lane]=halves((t.x+1)^0x13570000u);
    GroupMemoryBarrierWithGroupSync();
    dst.Store(4*(t.x^33u),halves(scratch[lane^33u]));
}
float masked(float4 p:SV_Position):SV_Target0 {
    uint value=src.Load(4*(uint(p.y)*128+uint(p.x)));
    if((value&1u)==0) discard;
    return float(value & 65535u);
}
float4 tri(uint i:SV_VertexID):SV_Position {
    return float4(i==1 ? 3 : -1, i==2 ? 3 : -1, 0, 1);
}
#ifdef RAY
RaytracingAccelerationStructure scene:register(t1);
[numthreads(32,1,1)]
void trace8(uint lane:SV_GroupIndex) {
    uint hits=0;
    [unroll] for(uint i=0;i<8;i++){
        RayDesc r;
        r.Origin=float3((float(lane)-16.0)/128.0,(float(i)-4.0)/64.0,-1.0);
        r.Direction=float3(0,0,1);
        r.TMin=0.001;
        r.TMax=2.0;
#ifdef MIXED
        // Even lanes hit on even iterations. Other rays miss the triangle.
        if(((lane+i)&1u)!=0)r.Origin.x+=4.0;
        RayQuery<RAY_FLAG_FORCE_NON_OPAQUE | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> q;
        q.TraceRayInline(scene,0,255,r);
        while(q.Proceed()){
            if(q.CandidateType()==CANDIDATE_NON_OPAQUE_TRIANGLE)
                q.CommitNonOpaqueTriangleHit();
        }
#else
        RayQuery<RAY_FLAG_NONE> q;
        q.TraceRayInline(scene,0,255,r);
        while(q.Proceed()) {}
#endif
        if(q.CommittedStatus()==COMMITTED_TRIANGLE_HIT){
#ifdef MIXED
            float2 uv=q.CommittedTriangleBarycentrics();
            if(q.CommittedInstanceIndex()!=0 || q.CommittedGeometryIndex()!=0 ||
               q.CommittedPrimitiveIndex()!=0 || !all(uv>0) || !(uv.x+uv.y<1))hits|=0x2000u;
#endif
            if(abs(q.CommittedRayT()-1.0)<0.001)hits|=1u<<i;
            else hits|=0x8000u;
        }else if(q.CommittedStatus()!=COMMITTED_NOTHING)hits|=0x4000u;
    }
    dst.Store(lane*4,(lane<<16)|hits);
}
[numthreads(32,1,1)]
void consume32(uint lane:SV_GroupIndex) {
    dst.Store(lane*4,dst.Load(lane*4)^0xb5801234u);
}
#endif
uint shade(float4 p:SV_Position):SV_Target0 {
    uint i=uint(p.y)*128+uint(p.x);
    uint value=src.Load(4*i);
#ifdef RAY
    RayDesc ray;
    ray.Origin=float3(0,0,-1);
    ray.Direction=float3(0,0,1);
    ray.TMin=0.001;
    ray.TMax=2;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene,0,255,ray);
    while(q.Proceed()) {}
    if(q.CommittedStatus()!=COMMITTED_TRIANGLE_HIT) return 0;
    if(abs(q.CommittedRayT()-1.0)>0.001) return 0;
#endif
    return value;
}
