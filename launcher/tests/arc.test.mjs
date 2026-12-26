import test from 'node:test'
import assert from 'node:assert/strict'
import { arcLabel, arcPreset, arcVisibility, discreteArc } from '../src/arc.ts'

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

test('B580 visibility changes only the named baseline, independent of console and API', () => {
  const { launch, picture } = arcVisibility()
  assert.deepEqual(launch, { resolution: '1920x1080', rt: 'hardware', asyncCompute: false })
  assert.deepEqual(picture, {
    ...arcPreset('balanced'), tree_quality: 'medium', global_illumination_quality: 'ultra',
    taa: '0', frame_generation: 'off', lod_scale: 'default', draw_scale: 'default',
    imposter_quality: 'default', grass_lod: 'default', small_cull_threshold: 'default',
  })
})

test('launcher exposes both English and Portuguese (Brazil) with quick sidebar toggle', async () => {
  const fs = await import('node:fs')
  const i18nSrc = fs.readFileSync(new URL('../src/i18n.ts', import.meta.url), 'utf8')
  const ptSrc = fs.readFileSync(new URL('../src/locales/pt-BR.ts', import.meta.url), 'utf8')
  const mainSrc = fs.readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8')
  assert.ok(i18nSrc.includes("['en', 'English']"))
  assert.ok(i18nSrc.includes("['pt-BR', 'Português (Brasil)']"))
  assert.ok(ptSrc.includes('"Launcher Language": "Idioma do launcher"'))
  assert.ok(mainSrc.includes('data-action="quick-lang" data-lang="en"'))
  assert.ok(mainSrc.includes('data-action="quick-lang" data-lang="pt-BR"'))
  assert.ok(mainSrc.includes("case 'quick-lang':"))
})
