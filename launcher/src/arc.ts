// Akito X Arc, 2026-12-12. Use the existing title settings and runtime ABI.
import type { Hardware } from './types'

export type ArcMode = 'quality' | 'balanced' | 'performance'
export function arcPreset(mode: ArcMode): Record<string, string> {
  return {
    upscaler: 'xess',
    upscaler_mode: mode,
    ray_reconstruction: 'off',
    reflex: 'off',
  }
}

// Visibility baseline only. Leave the chosen console, API, cap, input
// bindings and streaming budgets intact for paired Series S/X measurements.
export function arcVisibility() {
  return {
    launch: { resolution: '1920x1080', rt: 'hardware', asyncCompute: false },
    picture: {
      ...arcPreset('balanced'), taa: '0', frame_generation: 'off',
      global_illumination_quality: 'ultra', tree_quality: 'medium',
      imposter_quality: 'default', lod_scale: 'default', draw_scale: 'default',
      grass_lod: 'default', small_cull_threshold: 'default',
    },
  }
}

export function discreteArc(hw?: Hardware): boolean {
  if (!hw?.intelArc || hw.vendorId !== 0x8086) return false
  return hw.deviceId === 0xe20b || /\b[AB]\d{3}[Mm]?\b/i.test(hw.gpu ?? '')
}

export function arcLabel(hw: Hardware): string {
  return hw.vendorId === 0x8086 && hw.deviceId === 0xe20b
    ? 'Intel Arc B580'
    : (hw.gpu || 'Intel Arc').replace(/\((R|TM)\)/gi, '').trim()
}
