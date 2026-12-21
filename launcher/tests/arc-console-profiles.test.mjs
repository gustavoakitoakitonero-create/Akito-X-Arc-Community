import test from 'node:test'
import assert from 'node:assert/strict'
import { activeProfile, effectiveStep, profileName, estimateVram, consoleChoices } from '../src/consoleProfiles.ts'
import { readFileSync } from 'node:fs'
const {picture} = JSON.parse(readFileSync(new URL('../src/battlemage.json',import.meta.url)))
const capacity = 12118 * 1048576
const estimate = (id, res = '1920x1080', overrides = {}) => estimateVram(id, res, {...picture,...overrides}, capacity)
test('BM2 launch files default to Xbox, only the X companion flag selects Pro', () => {
  assert.equal(activeProfile({console:'series-s'}),'series-s')
  assert.equal(activeProfile({console:'series-s',consolePro:true}),'series-s')
  assert.equal(activeProfile({console:'series-x'}),'series-x')
  assert.equal(profileName(activeProfile({console:'series-x',consolePro:true})),'PS5 Pro')
})
test('three independent profiles and three increasing resolution estimates', () => {
  const rows = consoleChoices.map(({value})=> ['1920x1080','2560x1440','3840x2160'].map(res=>estimate(value,res).mib))
  for(const [hd,qhd,uhd] of rows) assert.ok(hd<qhd && qhd<uhd)
  assert.equal(rows[0][0],8000)
  assert.ok(rows[0][0]<rows[1][0] && rows[1][0]<rows[2][0])
  assert.equal(estimate('series-s').warning,false)
  assert.equal(estimate('ps5-pro','3840x2160').warning,true)
  assert.equal(estimate('series-s','default'),null)
  console.log('VRAM estimates (MiB)', JSON.stringify(rows))
})
test('VRAM changes with mode, texture and VRAM size without mutating picture', () => {
  const before=JSON.stringify(picture)
  assert.ok(estimate('series-x',undefined,{upscaler_mode:'quality'}).mib > estimate('series-x').mib)
  assert.ok(estimate('series-x',undefined,{texture_detail:'2 levels down'}).mib < estimate('series-x').mib)
  assert.equal(estimateVram('series-s','1920x1080',picture,8*1024**3).warning,true)
  assert.equal(JSON.stringify(picture),before)
})

test('B580 uses 100 ms on X and Pro and preserves S, overrides and unknown devices', () => {
  for (const {value: id} of consoleChoices) {
    assert.equal(effectiveStep(id,'auto',true),id==='series-s'?'battlemage':'100ms')
    assert.equal(effectiveStep(id,undefined,true),id==='series-s'?'battlemage':'100ms')
    assert.equal(effectiveStep(id,'auto',false),'battlemage')
    for (const override of ['original','100ms','battlemage'])
      assert.equal(effectiveStep(id,override,true),override)
  }
})
