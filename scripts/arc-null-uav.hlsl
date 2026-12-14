// SPDX-License-Identifier: GPL-3.0-or-later
RWByteAddressBuffer absent : register(u0);
RWByteAddressBuffer result : register(u1);

[numthreads(32, 1, 1)]
void main(uint id : SV_GroupIndex) {
    uint offset = id * 4;
    absent.Store(offset, 0x40000000u + id);
    DeviceMemoryBarrierWithGroupSync();
    result.Store2(id * 8, uint2(0xA5010000u + id, absent.Load(offset)));
}
