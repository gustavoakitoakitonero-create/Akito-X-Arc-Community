// Parse the existing Arc log only. The launcher appends several runs to the same file.
// A pipeline count can increase as the runtime discovers work. Do not extrapolate an ETA.
import {readFileSync} from 'node:fs'
import {basename,resolve} from 'node:path'
import {fileURLToPath} from 'node:url'

export function startup(log, series) {
  const lines = log.split(/\r?\n/)
  const device = lines.findLastIndex(x => x.includes('Akito X Arc: D3D12 adapter confirmed'))
  if (device < 0) throw Error('Sem confirmação do adaptador')
  const current = lines.slice(device)
  const stamp = s => Date.parse(s.match(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z/)?.[0] ?? '')
  const begin = stamp(current[0])
  const queue = [], windows = []
  let released = null, listed = null, drawn = null, mode = null
  for (const s of current) {
    const time = stamp(s)
    if (!Number.isFinite(time)) continue
    const init = s.match(/earlier runs are queued .*?queued=(\d+).*?drawn_preloads=(\d+)/)
    if (init) {
      listed = +init[1]
      drawn = +init[2]
      mode = 'full'
    }
    if (s.includes('selective startup for lazy compilation')) mode = 'selective'
    if (s.includes('every queued one is made, the title gets its input')) {
      const counts = Object.fromEntries([...s.matchAll(/(made|skipped_with_blob|manifest_skipped|kept_compute|kept_preloaded|preload_ram_skipped)=(\d+)/g)]
        .map(([,name,value])=>[name,Number(value)]))
      released ??= {utc_ms: time, since_adapter_s: (time-begin)/1000, ...counts}
    }
    const host = s.match(/([\d.]+) fps, ([\d.]+) ms\/frame .*?([\d.]+) draws\/frame;.*?\((\d+) being made\)/)
    if (host) queue.push({utc_ms:time,producer_fps:+host[1],mean_ms:+host[2],draws:+host[3],pending:+host[4]})
    const win = s.match(/times between presents over (\d+) frames: .*?median ([\d.]+), 95th percentile ([\d.]+), 99th ([\d.]+), longest ([\d.]+)/)
    if (win) windows.push({utc_ms:time,frames:+win[1],p50_ms:+win[2],p95_ms:+win[3],p99_ms:+win[4],longest_ms:+win[5]})
  }
  if(!Number.isFinite(begin) || !queue.length) throw Error('Sessão sem dados de apresentação')
  const last=queue.at(-1)
  const samples=[]
  let pid, exe, previous=0
  for (const {csv,meta} of series) {
    const [header,...rows]=csv.trim().split(/\r?\n/)
    if(!meta.complete||meta.exit_code!==0||meta.target!=='Core'||meta.rows!==rows.length||
       (pid && pid!==meta.pid)||(exe && exe!==meta.exe_sha256)) throw Error('Amostras incompatíveis')
    pid=meta.pid
    exe=meta.exe_sha256
    const labels=header.split(',')
    for(const row of rows) {
      const values=row.split(',')
      if(values.length!==labels.length)throw Error('Registro incompleto')
      const r=Object.fromEntries(labels.map((k,i)=>[k,values[i]===''?null:Number(values[i])]))
      if(r.pid!==pid || !(r.utc_ms>previous) || r.utc_ms<begin || r.utc_ms>last.utc_ms+15000)
        throw Error('Processo ou intervalo fora da sessão atual')
      previous=r.utc_ms
      samples.push(r)
    }
  }
  const stats=(key,unit=1,source=samples)=>{
    const values=source.map(s=>s[key]).filter(Number.isFinite).map(n=>n/unit)
    if(!values.length)return null
    return {n:values.length,mean:+(values.reduce((a,b)=>a+b,0)/values.length).toFixed(3),max:+Math.max(...values).toFixed(3)}
  }
  function phase(source) {
    return {
      n:source.length, cpu_process_pct:stats('cpu_process_pct',1,source),
      process_busiest_engine_pct:stats('process_busiest_engine_pct',1,source),
      process_vram_gib:stats('process_dedicated_bytes',2**30,source)
    }
  }
  return {
    scope:'Preparação DX12. Intervalos de Present por janela de log. Sem prova de gameplay, 1% low global ou FPS exibidos.',
    pid,exe,begin_utc:new Date(begin).toISOString(),queued_at_start:listed,previously_drawn:drawn,
    startup_mode:mode, input_release:released,
    before_release:phase(samples.filter(s=>!released||s.utc_ms<released.utc_ms)),
    after_release:released?phase(samples.filter(s=>s.utc_ms>=released.utc_ms)):null,
    first:queue[0],last,log_samples:queue.length,
    presentation_windows:windows.length,last_window:windows.at(-1),
    worst_window:windows.reduce((a,b)=>!a||b.longest_ms>a.longest_ms?b:a,null),
    same_pending_last_s:(last.utc_ms-(queue[1+queue.findLastIndex(q=>q.pending!==last.pending)].utc_ms))/1000,
    samples:samples.length,
    cpu_process_pct:stats('cpu_process_pct'),cpu_total_pct:stats('cpu_total_pct'),
    process_busiest_engine_pct:stats('process_busiest_engine_pct'),
    working_set_gib:stats('working_set_bytes',2**30),commit_gib:stats('private_commit_bytes',2**30),
    process_vram_gib:stats('process_dedicated_bytes',2**30),adapter_vram_gib:stats('adapter_dedicated_bytes',2**30),
    gpu_temp_c:stats('gpu_temp_c'),gpu_chip_watts:stats('igcl_gpu_chip_watts')
  }
}

if (process.argv[1] && resolve(process.argv[1])===fileURLToPath(import.meta.url)) {
  const [file,...captures]=process.argv.slice(2)
  if(!file) throw Error('Uso: node scripts/arc-startup.mjs launcher.log [arc-Core-*.csv ...]')
  const series=captures.map(path=>{
    const name=basename(path)
    const meta=JSON.parse(readFileSync(path.replace(/\.csv$/,'.json'),'utf8'))
    if(!/^arc-Core-\d+-\d+\.csv$/.test(name)||!name.endsWith('-'+meta.pid+'.csv'))throw Error('Nome ou PID incorreto')
    return {meta,csv:readFileSync(path,'utf8')}
  })
  console.log(JSON.stringify(startup(readFileSync(file,'utf8'),series),null,2))
}
