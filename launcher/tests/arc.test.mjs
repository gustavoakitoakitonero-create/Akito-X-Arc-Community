import test from 'node:test'
import assert from 'node:assert/strict'
import { arcLabel, arcPreset, discreteArc } from '../src/arc.ts'

const b580 = { intelArc: true, vendorId: 0x8086, deviceId: 0xe20b, gpu: null }

test('Arc B580 is selected by adapter ID even without a driver label', () => {
  assert.equal(arcLabel(b580), 'Intel Arc B580')
  assert.equal(discreteArc(b580), true)
  assert.equal(discreteArc({ ...b580, vendorId: 0x10de }), false)
  assert.equal(discreteArc(undefined), false)
})

test('discrete GPU capabilities are not inferred from generic Intel branding', () => {
  for (const [gpu, expected] of [
    ['Intel(R) Arc(TM) A770 Graphics', true],
    ['Intel(R) Arc(TM) B570 Graphics', true],
    ['Intel(R) Arc(TM) 140V GPU', false],
    ['Intel UHD Graphics 630', false],
  ]) assert.equal(discreteArc({ ...b580, deviceId: 0, gpu }), expected, gpu)
})

test('each preset selects XeSS and starts without generated frames', () => {
  for (const mode of ['quality', 'balanced', 'performance']) {
    const settings = arcPreset(mode)
    assert.equal(settings.upscaler_mode, mode)
    assert.equal(settings.upscaler, 'xess')
    assert.ok(!('frame_generator' in settings) && !('frame_generation' in settings))
    assert.equal(settings.reflex, 'off')
    assert.equal(settings.ray_reconstruction, 'off')
  }
})
