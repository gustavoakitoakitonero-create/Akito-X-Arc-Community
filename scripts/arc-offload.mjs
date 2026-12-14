// SPDX-License-Identifier: GPL-3.0-or-later
// Slots end at the telemetry timestamp. Clip both partial slots, never
// substitute a zero for a missing sample or attribute all drive IO to the game.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
const round=n=>Number.isFinite(n)?+n.toFixed(4):null
const mib=2**20
const digest=b=>createHash('sha256').update(b).digest('hex')
function requireValue(ok,why){if(!ok)throw Error(why)}
export function analyze(p,csv,pid,log){
  const from=Date.parse(p.anchorUTC),to=from+1000*p.seconds,n=p.overall.samples
  requireValue(p.reachedEnd&&to>from&&Number.isSafeInteger(n)&&n>0&&p.overall.mean.dlssfg_ms===0,'producer')
  requireValue(digest(log)===p.logSHA256.toLowerCase(),'source')
  const [head,...lines]=csv.trim().split(/\r?\n/)
  const names=head.replace(/^\uFEFF/,'').split(',')
  const cores=names.filter(k=>/^logical_cpu_\d+_pct$/.test(k)).length
  requireValue(cores>0&&new Set(names).size===names.length,'columns')
  let last,covered=0
  const slots=[]
  for(const line of lines){
    const vals=line.split(',')
    requireValue(names.length===vals.length,'incomplete row')
    const b=Object.fromEntries(names.map((k,i)=>[k,k==='adapter'?vals[i]:vals[i].trim()?Number(vals[i]):NaN]))
    requireValue(b.pid===pid&&b.adapter&&Number.isSafeInteger(b.utc_ms),'identity')
    if(last){
      let span=b.utc_ms-last.utc_ms
      requireValue(span>0&&last.adapter===b.adapter,'identity or clock')
      const ms=Math.min(to,b.utc_ms)-Math.max(from,last.utc_ms)
      if(ms>0){
        requireValue(span<=1500&&Math.abs(b.elapsed_ms-last.elapsed_ms-span)<=50,'gap')
        covered+=ms
        slots.push({a:last,b,ms,span})
      }
    }
    last=b
  }
  requireValue(covered===to-from,'coverage')
  const sum=f=>slots.reduce((s,x)=>s+f(x),0)
  const integral=k=>sum(({b,ms})=>b[k]*ms/1000)
  const delta=k=>round(sum(({a,b,ms,span})=>b[k]>=a[k]?(b[k]-a[k])*ms/span:NaN))
  const extrema=(k,fn)=>round(fn(...slots.filter(({b})=>b.utc_ms<=to).map(({b})=>b[k]/mib)))
  const drive=vol=>{
    const d='disk_'+vol+'_'
    const side=op=>{
      const rate=d+op+'s_s',ops=integral(rate)
      return {MiB:round(integral(d+op+'_Bs')/mib),ops:round(ops),ms:ops>0?round(sum(({b,ms})=>b[rate]===0?0:b[rate]*ms/1000*b[d+op+'_ms'])/ops):null}
    }
    return {read:side('read'),write:side('write')}
  }
  const counters=[]
  for(const line of log.split('\n')){
    const at=line.indexOf('arc bcpack: ')
    if(at<0)continue
    const t=Date.parse(line.split(' ')[0])
    if(t<from||t>to||!Number.isFinite(t))continue
    counters.push({t,...Object.fromEntries([...line.slice(at).matchAll(/(\w+)=(\d+)/g)].map(m=>[m[1],+m[2]]))})
  }
  let cache=null
  if(counters.length>=2){
    const first=counters[0],end=counters.at(-1)
    const diff=k=>{
      requireValue(counters.every((v,i)=>Number.isSafeInteger(v[k])&&(!i||v[k]>=counters[i-1][k])),'cache counter')
      return end[k]-first[k]
    }
    const ram=diff('ram_hits'),file=diff('file_hits'),miss=diff('misses'),errors=diff('errors'),count=ram+file+miss+errors
    cache={span:round((end.t-first.t)/1000),limitMiB:end.limit/mib,peakMiB:round(Math.max(...counters.map(v=>v.live))/mib),
      count,ram,file,miss,errors,ramPct:round(100*ram/count),totalPct:round(100*(ram+file)/count),fileMiB:round(diff('file_bytes')/mib),
      savedMiB:round(diff('avoided_bytes')/mib),meanFileCheckUs:round(diff('file_ns')/1000/file)}
  }
  const {p50,p95,p99,mean}=p.overall
  return {pid,anchor:p.anchorUTC,seconds:p.seconds,n,producer:p.budget.producerFPS,low1:p.budget.low1,zeroDraws:p.budget.zeroDraws,meanMs:mean.dt_ms,p50,p95,p99,draws:mean.draws,
    cores,slots:slots.length,processCpuMsPerInterval:round(10*cores*integral('cpu_process_pct')/n),
    busiestEngineMsPerInterval:round(10*integral('process_busiest_engine_pct')/n),gpuChipJPerInterval:round(integral('igcl_gpu_chip_watts')/n),
    peakRamMiB:extrema('working_set_bytes',Math.max),peakVramMiB:extrema('process_dedicated_bytes',Math.max),
    minAvailableMiB:extrema('ram_available_bytes',Math.min),minCommitFreeMiB:extrema('system_commit_headroom_bytes',Math.min),
    procFaults:delta('proc_faults'),procReadBytes:delta('proc_read_bytes'),procWriteBytes:delta('proc_write_bytes'),
    systemPagesIn:round(integral('pages_in_s')),c:drive('c'),e:drive('e'),cache,logSHA256:p.logSHA256,csvSHA256:digest(csv)}
}
// Direct standardization by producer draw count. These are synthetic means,
// not measured FPS or a claim of matching scenes.
export function standardize(reference,passes){
  const fields=['dt_ms','draws','prep_ms','gpu_wait_ms','thin_wait_ms','heapfeed_ms','pso_wait_ms']
  const keys=['0','2000','4000','6000','8000']
  const result=passes.map(p=>{
    requireValue(p.reachedEnd&&p.budget.zeroDraws===0&&p.seconds===reference.seconds&&p.overall.mean.dlssfg_ms===0,'unusable pass')
    const counts=keys.map(k=>p.bands[k]?.samples)
    requireValue(counts.every(v=>Number.isSafeInteger(v)&&v>0)&&counts.reduce((a,b)=>a+b)===p.overall.samples,'missing group')
    const entry={sha256:p.logSHA256}
    for(const key of fields){
      const value=keys.reduce((v,k)=>{
        const mean=p.bands[k].mean[key]
        requireValue(Number.isFinite(mean)&&mean>=0,'missing field '+key)
        return v+mean*reference.bands[k].samples
      },0)
      requireValue(Number.isFinite(value),'missing field')
      entry[key]=round(value/reference.overall.samples)
    }
    return entry
  })
  requireValue(passes.includes(reference),'reference')
  return result
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [p,csv,pid,log]=process.argv.slice(2)
  const read=f=>fs.readFileSync(f,'utf8')
  if(p==='--bands'){
    const passes=process.argv.slice(3).map(f=>JSON.parse(read(f)))
    console.log(JSON.stringify(passes.map(r=>({reference:r.logSHA256,means:standardize(r,passes)})),null,2))
  }else console.log(JSON.stringify(analyze(JSON.parse(read(p)),read(csv),Number(pid),read(log)),null,2))
}
