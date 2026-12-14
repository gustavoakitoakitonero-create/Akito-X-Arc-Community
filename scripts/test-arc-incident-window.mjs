// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {preWindow} from './arc-incident-window.mjs'
test('reject equal-time, straddling and post-removal measurements',()=>{
  const rows=[[999,1000],[1000,1001],[1900,1905],[1999,2000],[1999,2001],[2000,2001]].map(([start,end])=>({start,end}))
  assert.deepEqual(preWindow(rows,2000,1),[rows[1],rows[2]])
  assert.deepEqual(preWindow(rows,100,1),[])
})
