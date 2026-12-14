// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {inspect} from '../../scripts/arc-dxr-guards.mjs'

const ir=[
  '%1 = call i32 @dx.op.rayQuery_StateScalar.i32(i32 184, i32 %15)',
  '%2 = icmp eq i32 %1, 1',
  'br i1 %2, label %3, label %5',
  '; <label>:3    ; preds = %0',
  '%4 = call i1 @dx.op.rayQuery_StateScalar.i1(i32 192, i32 %15)',
].join('\n')

test('check the triangle edge of the matching query only',()=>{
  assert.equal(inspect(ir).guarded,1)
  assert.equal(inspect(ir.replace('icmp eq','icmp ne')).review,1)
  assert.equal(inspect(ir.replace('i32 192, i32 %15','i32 192, i32 %18')).review,1)
  assert.equal(inspect(ir.replace('preds = %0','preds = %0, %17')).review,1)
  assert.equal(inspect(ir.replace('icmp eq i32 %1, 1','icmp eq i32 %1, 0')).review,1)
  assert.equal(inspect(ir.replace('i32 192','i32 200')).getters,0)
})
