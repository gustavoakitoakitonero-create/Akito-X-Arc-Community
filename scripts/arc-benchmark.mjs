// Akito X Arc | Offline analysis of the runtime's bounded frame capture.
import { existsSync, readFileSync } from 'node:fs'
import { inspectScene } from './arc-scene.mjs'
import { resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const columns = 'frame,interval_us,draws,present_us,fg_us,prep_us,pre_prep_us,gpu_wait_us,worker_wait_us,reflex_us,pacer_us,heapfeed_us,pso_wait_us'.split(',')
const ms = us => Number((us / 1000).toFixed(3))
const rounded = x => Number(x.toFixed(3))

export function probeMode(txt, hasScene) {
  const tags = txt.split(/\r?\n/).filter(line=>line.startsWith('scene_probe='))
  const probe = tags[0]?.slice('scene_probe='.length) ?? null
  if (tags.length > 1 || ![null,'off','5x32'].includes(probe) || (probe==='5x32') !== hasScene)
    throw Error('Amostra da cena não corresponde ao resumo')
  return probe
}

export function analyse(csv) {
  const lines = csv.trimEnd().split(/\r?\n/)
  if (lines.shift() !== columns.join(',') || lines.length < 100 || lines.length > 100000)
    throw Error('Formato ou contagem de quadros inválida')
  const rows = []
  let sum = 0
  for (const line of lines) {
    const fields = line.split(',')
    if (fields.length !== columns.length || fields.some(v => !/^\d+$/.test(v)))
      throw Error('Linha incompleta ou campo inválido')
    const row = fields.map(Number)
    if (!row.every(Number.isSafeInteger) || row[0] !== rows.length + 1 || row[1] < 1 || row[1] > 4294967295)
      throw Error('Intervalo inválido ou sequência interrompida')
    if (sum >= 120000000) throw Error('Capturas misturadas')
    sum += row[1]
    rows.push(row)
  }
  if (sum < 120000000) throw Error('Captura com menos de 120 segundos')
  const ordered = rows.slice().sort((a, b) => a[1] - b[1])
  const n = rows.length
  const tail = ordered.slice(-Math.ceil(n * 0.01))
  const p = ratio => ms(ordered[Math.ceil(n * ratio) - 1][1])
  const avg = (values, i) => values.reduce((s, row) => s + row[i], 0) / values.length
  const costs = columns.slice(3).map((key, i) => ({
    counter: key, mean_ms: ms(avg(rows, i+3)), slowest_1pct_ms: ms(avg(tail, i+3)),
    difference_ms: ms(avg(tail, i+3) - avg(rows, i+3)),
  })).sort((a,b) => b.difference_ms - a.difference_ms)
  return {
    scope: 'Cadência do produtor em intervalos de Present. Extremos instantâneos por intervalo. Verifique o controle do personagem e o percurso por evidência independente.',
    frames: n, duration_s: sum / 1e6, base_fps: rounded(n * 1e6 / sum),
    successful_present_intervals: n,
    rendered_frames_verified: null, displayed_frames_verified: null,
    min_instant_fps: rounded(1e6 / ordered[n - 1][1]),
    max_instant_fps: rounded(1e6 / ordered[0][1]),
    low_1pct_fps: rounded(1e6 / avg(tail, 1)),
    low_0_1pct_fps: rounded(1e6 / avg(ordered.slice(-Math.ceil(n * 0.001)), 1)),
    p50_ms: p(0.50), p95_ms: p(0.95), p99_ms: p(0.99), worst_ms: p(1),
    frames_over_100ms: rows.filter(r => r[1] > 100000).length,
    frames_at_most_one_draw: rows.filter(r => r[2] <= 1).length,
    budgets: [30,60].map(fps => ({
      fps, budget_ms: ms(1e6/fps),
      // Intervals are recorded with microsecond precision.
      frames_above_budget: rows.filter(r => r[1] > Math.ceil(1e6 / fps)).length,
    })),
    note: 'Os contadores podem se sobrepor. Diferenças são indícios, sem atribuição automática de causa.',
    counters: costs,
    longest: ordered.slice(-5).reverse().map(r => ({frame:r[0], interval_ms:ms(r[1]), draws:r[2]})),
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length < 3) throw Error('Informe o caminho de pelo menos um CSV do Akito X Arc')
  for (const path of process.argv.slice(2)) {
    try {
      const data=readFileSync(path,'utf8')
      const report=analyse(data)
      const stem=path.replace(/\.csv$/i,'')
      const sceneFile=stem+'.scene.csv'
      const txt=existsSync(stem+'.txt') ? readFileSync(stem+'.txt','utf8') : ''
      const probe=probeMode(txt,existsSync(sceneFile))
      const scene = probe==='5x32' ? inspectScene(readFileSync(sceneFile,'utf8'),data) : null
      console.log(JSON.stringify({ file: path, ...report, probe, scene },null,2))
    }
    catch (err) { console.error(path, err.message); process.exitCode = 1 }
  }
}
