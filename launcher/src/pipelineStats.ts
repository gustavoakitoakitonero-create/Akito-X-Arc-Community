// Only count the engine's explicit totals. A pending queue can briefly
// reach zero while new PSOs are still being discovered.
export type PipelineStats = {
  loaded?: number
  compiled?: number
  failed?: number
}

export function pipelineStats(text: string): PipelineStats | null {
  const final = text.includes('every queued one is made')
  if (!final && !text.includes('pipeline blobs since the start')) return null
  function count(pattern: RegExp): number | undefined {
    const value = Number(text.match(pattern)?.[1])
    return Number.isSafeInteger(value) ? value : undefined
  }
  const loaded = count(final ? /\bloaded_from_blob=(\d+)\b/ : /\bloaded_with_blob=(\d+)\b/)
  const compiled = count(final ? /\bmade_without_blob=(\d+)\b/ : /\bmade_without=(\d+)\b/)
  const failed = count(/\bwrite_failed=(\d+)\b/)
  if (loaded === undefined && compiled === undefined && failed === undefined) return null
  return { loaded, compiled, failed }
}
