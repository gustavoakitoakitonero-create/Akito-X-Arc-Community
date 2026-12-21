import type { LaunchOptions, Values } from './types'

export const consoleChoices = [
  { value: 'series-s', label: 'Series S' },
  { value: 'series-x', label: 'Series X' },
  { value: 'ps5-pro', label: 'PS5 Pro' },
] as const
export type ProfileId = typeof consoleChoices[number]['value']

export function activeProfile(launch: Pick<LaunchOptions, 'console' | 'consolePro'>): ProfileId {
  return launch.console !== 'series-x' ? 'series-s' : launch.consolePro ? 'ps5-pro' : 'series-x'
}

export function profileName(id: ProfileId): string {
  return consoleChoices.find(choice => choice.value === id)!.label
}

// B580, DX12, hardware RT. Use the approximate BM2 1080p footprint as an anchor.
// Profile and pixel deltas adapted from VODKA v0.9.0-rc.1/vram-model.json, GPL-3.0.
// This is a planning estimate. No memory or quality settings are changed here.
export function estimateVram(id: ProfileId, resolution: string, picture: Values, bytes?: number | null) {
  const parsed = /^(\d+)x(\d+)$/.exec(resolution)
  if (!parsed || !+parsed[1] || !+parsed[2]) return null
  const [w, h] = [+parsed[1], +parsed[2]]
  const capacity = bytes && bytes > 0 ? bytes / 1048576 : null
  const high = capacity === null || capacity >= 10240
  const x = id === 'series-s' ? 0 : high ? 1050 : 450
  const pro = id !== 'ps5-pro' ? 0 : high ? 1100 : 950
  const mode = picture.upscaler === 'off' ? 'native' : picture.upscaler_mode
  const scales: Record<string, number> = {
    'ultra performance': 1 / 3, performance: 0.5, balanced: 1 / 1.7,
    quality: 2 / 3, 'ultra quality': 0.77, native: 1,
  }
  const scale = scales[mode] ?? 1
  const aligned = (n: number) => Math.ceil(n * scale / 16) * 16
  const out = Math.max(-120, Math.min(2000, 105 * (w * h - 1920 * 1080) / 1e6))
  const input = Math.max(-180, Math.min(3000, 260 * (aligned(w) * aligned(h) - 1136 * 640) / 1e6))
  const textures = picture.texture_detail === '1 level down' ? (high ? 320 : 150)
    : picture.texture_detail === '2 levels down' ? (high ? 560 : 250) : 0
  const fg = ({ '2x': 290, '3x': 340, '4x': 390 } as Record<string, number>)[picture.frame_generation] ?? 0
  const mib = Math.round(8000 + x + pro + out + input - textures + fg)
  const limit = capacity ? Math.min(10240, Math.max(0, capacity - Math.max(960, Math.min(1600, capacity * 0.12)))) : 10240
  return { mib, limit, warning: mib > limit }
}

export function effectiveStep(id: ProfileId, requested: LaunchOptions['gameStep'], b580: boolean) {
  if (requested && requested !== 'auto') return requested
  return b580 && id !== 'series-s' ? '100ms' : 'battlemage'
}
