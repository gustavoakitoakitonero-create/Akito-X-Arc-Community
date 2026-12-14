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

export function discreteArc(hw?: Hardware): boolean {
  if (!hw?.intelArc || hw.vendorId !== 0x8086) return false
  return hw.deviceId === 0xe20b || /\b[AB]\d{3}[Mm]?\b/i.test(hw.gpu ?? '')
}

export function arcLabel(hw: Hardware): string {
  return hw.vendorId === 0x8086 && hw.deviceId === 0xe20b
    ? 'Intel Arc B580'
    : (hw.gpu || 'Intel Arc').replace(/\((R|TM)\)/gi, '').trim()
}
