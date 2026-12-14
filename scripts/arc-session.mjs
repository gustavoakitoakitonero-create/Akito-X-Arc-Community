// Correlate a completed producer sample with the same process's OS counters.
// No inference about input, gameplay, displayed FPS or GPU rendering completeness.
import { analyse, probeMode } from './arc-benchmark.mjs'
import { inspectScene } from './arc-scene.mjs'
import { existsSync, readFileSync } from 'node:fs'
import { basename, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const gpuFields = 'elapsed_us,local_budget_bytes,local_usage_bytes,shared_budget_bytes,shared_usage_bytes,output_w,output_h,last_xess_w,last_xess_h'
function rows(csv, expected) {
  const [first,...lines] = csv.trimEnd().split(/\r?\n/)
  if (!lines.length || (expected && first !== expected)) throw Error('Cabeçalho ou dados ausentes')
  const keys = first.split(',')
  if (new Set(keys).size !== keys.length) throw Error('Coluna duplicada')
  return lines.map(line => {
    const fields = line.split(',')
    if (fields.length !== keys.length) throw Error('Colunas incompletas')
    return Object.fromEntries(fields.map((field,i) => {
      if (keys[i] === 'adapter') return [keys[i],field]
      if (field === '') return [keys[i],null]
      if (!/^\d+(\.\d+)?$/.test(field) || !Number.isFinite(+field)) throw Error('Valor inválido')
      return [keys[i],+field]
    }))
  })
}

function stats(values) {
  const v = values.filter(Number.isFinite)
  return v.length ? {count:v.length, min:Math.min(...v), max:Math.max(...v),
    mean:Number((v.reduce((a,b)=>a+b,0)/v.length).toFixed(3))} : null
}

export function correlate(name, intervals, dxgi, txt, metrics, meta, sceneCsv) {
  const id = /^arc-(\d+)-(\d+)\.csv$/.exec(basename(name))
  if (!id || meta.target !== 'Core' || meta.pid !== Number(id[2]) || meta.complete !== true || meta.exit_code !== 0)
    throw Error('Processo incorreto ou coleta incompleta')
  const frame = analyse(intervals)
  const lines = txt.trim().split(/\r?\n/)
  const fields = lines.filter(s=>s.includes('=')).map(s=>s.split('='))
  const claims = Object.fromEntries(fields)
  if (fields.some(row=>row.length!==2) || Object.keys(claims).length!==fields.length) throw Error('Resumo ambíguo')
  if (claims.api !== 'D3D12' || claims.frame_generation !== 'off' ||
      +claims.successful_present_intervals !== frame.frames || +claims.frames !== frame.frames ||
      +claims.elapsed_us !== Math.round(frame.duration_s * 1e6)) throw Error('Resumo incompatível')
  const probe = probeMode(txt,sceneCsv != null)
  const scene = probe==='5x32' ? inspectScene(sceneCsv,intervals) : null
  const end = Number(id[1]), start = end - frame.duration_s * 1000
  const gpu = rows(dxgi, gpuFields)
  const system = rows(metrics)
  if (!Number.isSafeInteger(end) || system.length !== meta.rows || system.length !== meta.requested_s ||
      !/^[0-9a-f]{64}$/i.test(meta.exe_sha256) || !/^[0-9a-f]{64}$/i.test(meta.collector_sha256))
    throw Error('Metadados inconsistentes')
  const adapter = system[0].adapter
  if (!/^luid_0x[0-9a-f]+_0x[0-9a-f]+_phys_0$/i.test(adapter)) throw Error('Adaptador ausente')
  for (const [i,r] of system.entries()) {
    if (r.pid !== meta.pid || r.adapter !== adapter || !Number.isSafeInteger(r.utc_ms) ||
        !Number.isSafeInteger(r.elapsed_ms) || (i && (r.utc_ms <= system[i-1].utc_ms ||
        r.elapsed_ms <= system[i-1].elapsed_ms)) ||
        Math.abs(r.utc_ms - r.elapsed_ms - (system[0].utc_ms - system[0].elapsed_ms)) > 200)
      throw Error('Relógio, adaptador ou PID mudou')
  }
  const selected = system.filter(r=>r.utc_ms >= start && r.utc_ms <= end)
  const maxGap = Math.max(...selected.map((r,i)=>r.utc_ms-(selected[i-1]?.utc_ms ?? start)),
                          end - (selected.at(-1)?.utc_ms ?? start))
  if (maxGap > 2000 || selected.length < Math.floor(frame.duration_s * 0.95)) throw Error('Cobertura insuficiente')
  const resolutions = new Set()
  const gaps = []
  for (const [i,r] of gpu.entries()) {
    if (!Number.isSafeInteger(r.elapsed_us) || r.elapsed_us >= +claims.elapsed_us ||
        (i ? r.elapsed_us <= gpu[i-1].elapsed_us : r.elapsed_us !== 0))
      throw Error('Sequência DXGI inválida')
    const pair = (w,h) => w > 0 && h > 0 ? w+'x'+h : 'unknown'
    resolutions.add(pair(r.last_xess_w,r.last_xess_h)+' -> '+pair(r.output_w,r.output_h))
    gaps.push((gpu[i+1]?.elapsed_us ?? +claims.elapsed_us) - r.elapsed_us)
  }
  const margin = gpu.map(r => r.local_usage_bytes == null || r.local_budget_bytes == null ?
    null : r.local_budget_bytes - r.local_usage_bytes)
  return {
    scope:'Alinhamento aproximado pelo instante de gravação. XeSS ausente não comprova resolução nativa.',
    pid:meta.pid, start_ms:start, end_ms:end, probe, automatic_walk:claims.automatic_walk==='true',
    producer:frame, scene, adapter, exe_sha256:meta.exe_sha256, collector_sha256:meta.collector_sha256,
    telemetry_samples:selected.length, max_gap_ms:maxGap, dxgi_samples:gpu.length,
    dxgi_max_gap_us:Math.max(...gaps), xess_to_output:[...resolutions],
    local_headroom_bytes:stats(margin), local_over_budget_samples:margin.filter(v=>v!=null && v<0).length,
    process_dxgi_usage_bytes:stats(gpu.map(r=>r.local_usage_bytes)),
    os:Object.fromEntries(Object.keys(system[0]).slice(4).map(k=>[k,stats(selected.map(r=>r[k]))]))
  }
}

export function compareProbe(a,b) {
  const [base,on] = a.probe==='off' ? [a,b] : [b,a]
  if (base.probe!=='off' || on.probe!=='5x32' || !base.automatic_walk || !on.automatic_walk ||
      !on.scene?.coverage.comparable || base.scene || Math.max(a.start_ms,b.start_ms)<Math.min(a.end_ms,b.end_ms)+9999 ||
      ['pid','adapter','exe_sha256','collector_sha256'].some(k=>a[k]!==b[k]))
    throw Error('Percursos, processo ou janelas incompatíveis')
  if ([a,b].some(r=>r.dxgi_max_gap_us>2000000 || r.xess_to_output.length!==1 ||
      r.xess_to_output[0].includes('unknown')) || a.xess_to_output[0]!==b.xess_to_output[0])
    throw Error('Resolução variável, desconhecida ou sem cobertura')
  const delta = (off,on) => Number.isFinite(off) && Number.isFinite(on) ? Number((on-off).toFixed(4)) : null
  const means = r => 1000*r.producer.duration_s/r.producer.frames
  return {
    scope:'Com análise de cena menos sem análise. Confirme percurso, câmera, gráficos e carga equivalentes. Os dois lados mantêm o gravador e a telemetria. O resultado isolado não prova causalidade ou gameplay.',
    first:a.start_ms<b.start_ms?a.probe:b.probe,
    delta_mean_interval_ms:delta(means(base),means(on)),
    delta_percent_mean_interval:delta(100,100*means(on)/means(base)),
    producer_delta:Object.fromEntries(['base_fps','low_1pct_fps','p50_ms','p95_ms','p99_ms','worst_ms','frames_over_100ms']
      .map(k=>[k,delta(base.producer[k],on.producer[k])])),
    os_mean_delta:Object.fromEntries(Object.keys(base.os).map(k=>[k,delta(base.os[k]?.mean,on.os[k]?.mean)])),
    gameplay_verified:null, reference:base, sampled:on
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [, , capture, telemetry, other] = process.argv
  if (![4,5].includes(process.argv.length) || !process.argv.slice(2).every(p=>p.endsWith('.csv')))
    throw Error('Informe o CSV dos intervalos, o CSV da telemetria e, opcionalmente, o segundo CSV dos intervalos')
  const load = file => readFileSync(file,'utf8')
  const metrics = load(telemetry), meta = JSON.parse(load(telemetry.slice(0,-4)+'.json'))
  function session(file) {
    const stem=file.slice(0,-4)
    const scene=existsSync(stem+'.scene.csv') ? load(stem+'.scene.csv') : undefined
    return correlate(file,load(file),load(stem+'.dxgi.csv'),load(stem+'.txt'),metrics,meta,scene)
  }
  const a = session(capture)
  console.log(JSON.stringify(other ? compareProbe(a,session(other)) : a,null,2))
}
