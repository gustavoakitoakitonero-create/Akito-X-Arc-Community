// SPDX-License-Identifier: GPL-3.0-or-later
// Five or 31 independent instances. Meshlet 0 is a triangle, meshlet 1 a quad.
// The two output partitions deliberately have different prefix sums.
RWByteAddressBuffer trace : register(u0);
cbuffer Case : register(b0) { uint packing; uint corrupt; uint nearCase;
#ifdef COUNT_AUDIT
    uint countCase;
#endif
}
#ifdef COUNT_AUDIT
groupshared uint2 referenceCounts;
// Isolated negative controls only. The simulated counts never reach
// SetMeshOutputCounts or the code that writes vertices, faces or indices.
void auditCounts(uint group, uint lane, uint vertices, uint primitives, uint leader) {
    bool hasZero = WaveActiveAnyTrue(lane==0);
    uint v = vertices - (uint)(countCase==1 && !hasZero);
    uint p = primitives - (uint)(countCase==2 && !hasZero);
    if (countCase==3 && WaveGetLaneIndex()==0) v--;
    bool sameV = WaveActiveAllEqual(v);
    bool sameP = WaveActiveAllEqual(p);
    if (lane==0) referenceCounts=uint2(v,p);
    GroupMemoryBarrierWithGroupSync();
    uint flags = (uint)!sameV | ((uint)!sameP << 1)
               | ((uint)(v!=referenceCounts.x) << 2) | ((uint)(p!=referenceCounts.y) << 3);
    trace.Store4(245760+16*(128*group+lane), uint4(leader,v,p,flags));
}
#endif
struct Vertex { float4 pos : SV_Position; };
struct Face { nointerpolation uint id : TEXCOORD0; };
uint nv(uint i) { return 3 + (i & 1); }
uint np(uint i) { return 1 + (i & 1); }
#ifdef WIDE
#define INSTANCES 31
#define VMAX 112
#define PMAX 48
[numthreads(128,1,1)]
#else
#define INSTANCES 5
#define VMAX 16
#define PMAX 8
[numthreads(32,1,1)]
#endif
[outputtopology("triangle")]
void meshMain(uint3 group : SV_GroupID, uint lane : SV_GroupIndex,
              out vertices Vertex vertex[VMAX], out indices uint3 triangles[PMAX],
              out primitives Face faces[PMAX]) {
    uint start = group.x * packing;
    uint end = min(start + packing, (uint)INSTANCES);
    uint vertices = 0, primitives = 0;
    for (uint i=start; i<end; ++i) {
        vertices += nv(i);
        primitives += np(i);
    }
    SetMeshOutputCounts(vertices, primitives);
    if (lane==0) trace.Store4(group.x*16, uint4(start,end,vertices,primitives));
    // All active lanes participate before branching on the vertex count.
    uint firstLane = WaveReadLaneFirst(lane);
#ifdef COUNT_AUDIT
    auditCounts(group.x,lane,vertices,primitives,firstLane);
#endif
    if (lane==0) trace.Store(508,WaveGetLaneCount());
    if (lane<vertices) {
        uint owner=start, index=lane;
        while (index>=nv(owner)) { index-=nv(owner); ++owner; }
#ifdef WIDE
        float x=4+(owner%4)*30+(index&1)*12;
        float y=1+(owner/4)*10+(index>>1)*8;
#else
        float x=8+owner*22+(index&1)*12;
        float y=16+(owner&1)*24+(index>>1)*8;
#endif
        Vertex v;
#ifdef EYE_AUDIT
        // 3/4: W changes sign, 5/6: W=0 at the left, 7/8: all behind.
        // The visible near intersection has W=1/2 for both Z conventions.
        bool left = (index&1)==0;
        float w = nearCase>=7 ? -0.5 : left ? (nearCase<5 ? -0.5 : 0.0) : 1.0;
        float z = (nearCase&1) ? w-0.5 : 0.5;
        float xh = (x+(left ? 12 : 0))*w - (left ? (nearCase<5 ? 9 : 6) : 0);
        float yh = (y-8*(index>>1))*w + 4*(index>>1);
        v.pos=float4(xh/64-w, w-yh/40, z, w);
#else
        // Keep projected XY fixed. Clip half of each instance at z=0 or z=w.
        bool outside = nearCase!=0 && (index&1)==0;
        float w = nearCase==0 ? 1.0 : (outside ? 0.5 : 1.5);
        float z = outside ? (nearCase==1 ? -0.5 : 1.5) : 0.5;
        v.pos=float4(x/64-1, 1-y/40, z, 1)*w;
#endif
        vertex[lane]=v;
        uint location = 512 + 32*(112*group.x+lane);
        trace.Store(188928+4*(112*group.x+lane),firstLane);
        trace.Store4(location,uint4(owner,owner&1,index,lane));
        trace.Store4(location+16,asuint(v.pos));
    }
    if (lane<primitives) {
        uint owner=start, face=lane, base=0;
        while(face>=np(owner)) {
            face-=np(owner);
            base+=nv(owner);
            ++owner;
        }
        uint3 local=face==0 ? uint3(0,1,2) : uint3(2,1,3);
        uint3 remap=base+local;
        // Both negative controls use a legal vertex from another instance.
        // In case 2 both owners even have the same meshlet ID.
#ifdef EYE_AUDIT
        // Keep the injected corner in front of the eye, from instance 0.
        if (corrupt!=0 && owner==corrupt && face==0) remap.y=1;
#else
        if (corrupt!=0 && owner==corrupt && face==0) remap.x=0;
#endif
        triangles[lane]=remap;
        Face f;
        f.id=owner;
        faces[lane]=f;
        uint location=115200+48*(48*group.x+lane);
        trace.Store4(location,uint4(owner,owner&1,base,face));
        trace.Store4(location+16,uint4(local,vertices));
        trace.Store4(location+32,uint4(remap,primitives));
    }
}
void ps(float4 pos:SV_Position, nointerpolation uint id:TEXCOORD0) {
    uint2 p=uint2(pos.xy);
    if (p.x<128 && p.y<80) {
        uint ignored;
        trace.InterlockedOr(204800+4*(p.y*128+p.x),1u<<id,ignored);
    }
}
