// SPDX-License-Identifier: GPL-3.0-or-later
// Compare logged intervals by draw load, never infer scanout or gameplay.
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'

const fields='dt_ms draws dlssfg_ms prep_ms gpu_wait_ms thin_wait_ms heapfeed_ms pso_wait_ms making'.split(' ')
const round=x=>Number(x.toFixed(3))
function summary(rows) {
  const ordered=rows.slice().sort((a,b)=>a.dt_ms-b.dt_ms)
  const tail=ordered.slice(-Math.ceil(ordered.length/100))
  const stat=sample=>Object.fromEntries(fields.map(k=>[k,round(sample.reduce((s,x)=>s+x[k],0)/sample.length)]))
  const p=q=>ordered[Math.ceil(q*ordered.length)-1].dt_ms
  const waits=rows.map(x=>x.heapfeed_ms).sort((a,b)=>a-b)
  const percentile=q=>waits[Math.ceil(q*waits.length)-1]
  const writerWaitMs={p50:percentile(.5),p95:percentile(.95),p99:percentile(.99),max:waits.at(-1),
    atLeast1:waits.filter(v=>v>=1).length,atLeast4:waits.filter(v=>v>=4).length}
  return {samples:rows.length,mean:stat(rows),slowestPercent:stat(tail),p50:p(.5),p95:p(.95),p99:p(.99),
    writerWaitMs,over100:rows.filter(x=>x.dt_ms>100).length}
}

// Bin by observed host wait. Attribute the frame's excess once, never add
// overlapping timers or infer a GPU bottleneck from its bin.
function misses30(rows) {
  const out={}
  for(const r of rows) {
    if(r.dt_ms<=1000/30)continue
    const band=r.gpu_wait_ms<1?'below1':r.gpu_wait_ms<8?'from1to8':'atLeast8'
    const g=out[band]??={count:0,excessMs:0,draws:0,prep_ms:0,thin_wait_ms:0,gpu_wait_ms:0}
    g.count++
    g.excessMs+=r.dt_ms-1000/30
    for(const k of ['draws','prep_ms','thin_wait_ms','gpu_wait_ms'])g[k]+=r[k]
  }
  for(const g of Object.values(out)) {
    g.excessMs=round(g.excessMs)
    for(const k of ['draws','prep_ms','thin_wait_ms','gpu_wait_ms'])g[k]=round(g[k]/g.count)
  }
  return out
}

// Explicit windows use timestamps of completed intervals. Validate continuity
// through the next boundary to avoid counting only slow frames in sparse logs.
function budget(rows,anchor,seconds,next) {
  if(!rows.length || !next) throw Error('incomplete window')
  const counts=Array(seconds).fill(0)
  let last
  for(const x of [...rows,next]) {
    if(last===undefined ? x.time-x.dt_ms>anchor+1.1 :
      x.time<=last || Math.abs(x.time-last-x.dt_ms)>1.1) throw Error('missing or unordered intervals')
    if(x!==next) counts[Math.floor((x.time-anchor)/1000)]++
    last=x.time
  }
  const ordered=rows.map(x=>x.dt_ms).sort((a,b)=>b-a)
  const rate=a=>round(1000*a.length/a.reduce((s,v)=>s+v,0))
  return {producerFPS:rate(ordered),low1:rate(ordered.slice(0,Math.ceil(rows.length/100))),
    lowPointOne:rate(ordered.slice(0,Math.ceil(rows.length/1000))),
    worstFrameMs:ordered[0],tailCount1:Math.ceil(rows.length/100),tailCountPointOne:Math.ceil(rows.length/1000),
    minPerSecond:Math.min(...counts),maxPerSecond:Math.max(...counts),
    secondsAtLeast30:counts.filter(n=>n>=30).length,zeroDraws:rows.filter(x=>!x.draws).length,
    missed30ByGpuWait:misses30(rows),
    overBudget30:Object.fromEntries(['dt_ms','gpu_wait_ms','prep_ms','thin_wait_ms','pso_wait_ms']
      .map(k=>[k,rows.filter(x=>x[k]>1000/30).length]))}
}

// Scheduled event time can overlap unrelated work. Partition the observed
// excess without treating the timers as additive or as saved time.
function pace30(rows) {
  const groups={}
  const band=n=>n<1?'lt1':n<8?'1to8':'ge8'
  for(const r of rows) {
    if(!Number.isFinite(r.frame_wait_ms))throw Error('missing scheduled wait')
    const key='host_'+band(r.gpu_wait_ms)+'_clock_'+band(r.frame_wait_ms)
    const g=groups[key]??={count:0,late:0,excessMs:0,draws:0,prep_ms:0,thin_wait_ms:0,frame_wait_ms:0,gpu_wait_ms:0}
    g.count++
    if(r.dt_ms<=1000/30)continue
    g.late++
    g.excessMs+=r.dt_ms-1000/30
    for(const k of ['draws','prep_ms','thin_wait_ms','frame_wait_ms','gpu_wait_ms'])g[k]+=r[k]
  }
  for(const g of Object.values(groups)) {
    g.excessMs=round(g.excessMs)
    for(const k of ['draws','prep_ms','thin_wait_ms','frame_wait_ms','gpu_wait_ms'])g[k]=g.late?round(g[k]/g.late):null
  }
  return groups
}
export function loadBands(text,seconds=30,startUTC,clock='hitch') {
  if(clock==='pace' && !startUTC)throw Error('pace requires explicit anchor')
  if(clock!=='hitch' && (!['prep','pace'].includes(clock)||!startUTC))throw Error('invalid interval clock')
  let pending,maxLagMs=0
  if (!(Number.isInteger(seconds)&&seconds>0&&seconds<=600)) throw Error('invalid window')
  const intervals=[]
  let anchor,builds=0
  if(startUTC!==undefined) {
    anchor=Date.parse(startUTC)
    if(!Number.isFinite(anchor)||!startUTC.endsWith('Z')) throw Error('invalid UTC anchor')
  }
  for (const line of text.split(/\r?\n/)) {
    if (line.includes('Akito X Arc build build=') && ++builds>1) throw Error('mixed sessions')
    if(clock==='prep' && line.includes('Arc prep v1 ')){
      if(pending)throw Error('unpaired preparation clock')
      pending=line
      continue
    }
    if (!line.includes('host: hitch: frame interval exceeded threshold ')) continue
    let time=Date.parse(line.match(/\b\d{4}-\d\d-\d\dT[\d:.]+Z\b/)?.[0])
    const x=Object.fromEntries([...line.matchAll(/\b([a-z_]+)=(\d+(?:\.\d+)?)(?=\s|$)/g)].map(m=>[m[1],Number(m[2])]))
    if (!Number.isFinite(time)||!fields.every(k=>Number.isFinite(x[k]))||x.dt_ms<=0||
        !Number.isSafeInteger(x.draws)||!Number.isSafeInteger(x.making)) throw Error('invalid interval')
    if (x.dlssfg_ms!==0) throw Error('unexpected frame generation time')
    // Optional independent first timestamp for the whole run. No per-row
    // fallback or re-timing. Durations and accounting still come from hitch.
    if(clock==='prep'){
      if(!pending)throw Error('missing preparation clock')
      const first=Date.parse(pending.split(' ',1)[0])
      const lag=time-first
      const p=Object.fromEntries([...pending.matchAll(/\b([a-z_]+)=(\d+)(?=\s|$)/g)].map(m=>[m[1],Number(m[2])]))
      if(!(lag>=0&&lag<=100)||p.draws!==x.draws||
         [[p.dt_us,x.dt_ms],[p.prep_us,x.prep_ms],[p.gpu_us,x.gpu_wait_ms],[p.thin_us,x.thin_wait_ms]]
           .some(([us,ms])=>!(Math.abs(us-ms*1000)<=50.001)))throw Error('mismatched preparation clock')
      maxLagMs=Math.max(maxLagMs,lag)
      time=first
      pending=undefined
    }
    if (anchor===undefined && x.draws>=4000) anchor=time
    if (anchor!==undefined) intervals.push({...x,time})
  }
  if(pending)throw Error('unpaired preparation clock')
  if (!intervals.length) throw Error('no sample in range')
  const end=anchor+seconds*1000
  const rows=intervals.filter(x=>x.time>=anchor && x.time<end)
  const bands={}
  for (const [start,stop] of [[0,2000],[2000,4000],[4000,6000],[6000,8000],[8000,Infinity]]) {
    const sample=rows.filter(x=>x.draws>=start && x.draws<stop)
    if (sample.length) bands[start]=summary(sample)
  }
  return {logSHA256:createHash('sha256').update(text).digest('hex'),anchorUTC:new Date(anchor).toISOString(),
    ...(clock==='prep'?{clock,maxLagMs}:{}),
    ...(clock==='pace'?{pace30:pace30(rows)}:{}),
    budget:startUTC===undefined?undefined:budget(rows,anchor,seconds,intervals.find(x=>x.time>=end)),
    note:startUTC!==undefined
      ? 'Janela UTC explícita do produtor. Custos sobrepostos. Sem validação de gameplay, imagens únicas ou FPS exibido.'
      : 'Intervalos registrados desde a primeira amostra com 4.000 ou mais desenhos. Grupos pelo limite inferior inclusivo. Custos sobrepostos, cenas sem pareamento. Sem validação de gameplay ou FPS exibido.',
    seconds,reachedEnd:intervals.some(x=>x.time>=end),overall:summary(rows),bands}
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [file,out,start,seconds,mode]=process.argv.slice(2)
  const result=loadBands(fs.readFileSync(file,'utf8'),Number(seconds??(start?120:30)),start,mode)
  if (out) fs.writeFileSync(out,JSON.stringify(result,null,2)+'\n',{flag:'wx'})
  console.log(result.anchorUTC,result.reachedEnd,result.overall)
  if(result.budget) console.log(result.budget)
  console.table(Object.entries(result.bands).map(([from,b])=>({from,n:b.samples,...b.mean,p95:b.p95,p99:b.p99})))
}
