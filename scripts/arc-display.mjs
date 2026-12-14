// SPDX-License-Identifier: GPL-3.0-or-later
// Intel PresentMon 2.5.1, frame query. Tag times at the OS display change,
// not at Present or at the service poll. No claim of pixel uniqueness.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'

const header='chain,qpc,frame_type,display_ms,until_display_ms,gpu_busy_ms,between_ms,dropped'
function requireData(ok,why){if(!ok)throw new Error(why)}
function anchor(line,kind) {
  const [key,...rest]=line.split(',')
  requireData(key==='# '+kind && rest.length===4 && rest.every(v=>/^\d+$/.test(v)),'invalid clock anchor')
  const [a,b,epoch,hz]=rest.map(BigInt)
  requireData(hz>0n && b>=a && (b-a)*1000n<=hz,'uncertain QPC')
  return {q:(a+b)/2n,epoch,hz}
}
const round=v=>+v.toFixed(4)
function stats(samples) {
  if(!samples.length)return null
  const t=[...samples].sort((a,b)=>a-b)
  const p=q=>round(t[Math.ceil(q*t.length)-1])
  return {n:t.length,mean:round(t.reduce((a,b)=>a+b)/t.length),p50:p(.5),p95:p(.95),p99:p(.99),max:p(1)}
}
function tailRate(samples,fraction) {
  const v=[...samples].sort((a,b)=>b-a).slice(0,Math.ceil(samples.length*fraction))
  return round(1000*v.length/v.reduce((a,b)=>a+b))
}

export function displayWindow(csv,pid,anchorUTC,seconds=120) {
  const start=Date.parse(anchorUTC),span=seconds*1000
  requireData(Number.isFinite(start)&&anchorUTC.endsWith('Z')&&Number.isInteger(seconds)&&seconds>0&&seconds<=480,'window')
  const lines=csv.trim().split(/\r?\n/)
  requireData(Number.isSafeInteger(pid)&&pid>0&&lines.shift()==='# pid,'+pid,'wrong PID')
  const a=anchor(lines.shift(),'begin'),b=anchor(lines.pop(),'end')
  requireData(lines.shift()===header && a.hz===b.hz && b.q>a.q,'header or frequency')
  const ms=q=>Number(q-a.q)*1000/Number(a.hz)
  const skew=Number(b.epoch-a.epoch)/1e4-ms(b.q)
  requireData(Math.abs(skew)<10,'UTC clock changed')
  const atStart=Number(a.epoch-BigInt(start)*10000n)/1e4
  const chains=new Map()
  for(const l of lines){
    const fields=l.split(',')
    requireData(fields.length===8 && fields.every(v=>v.length>0),'short row')
    const [chain,raw,kind,dur,lat,busy,gap,dropped]=fields
    requireData(/^[1-9]\d*$/.test(chain)&&/^\d+$/.test(raw)&&/^\d+$/.test(kind)&&/^[01]$/.test(dropped),'event identity')
    const t=ms(BigInt(raw))
    const present=atStart+t*(1+skew/ms(b.q))
    const row={present,kind:+kind,dur:+dur,lat:+lat,busy:+busy,gap:+gap,dropped:+dropped}
    if(!chains.has(chain))chains.set(chain,[])
    chains.get(chain).push(row)
  }
  const data=[...chains.values()].filter(arr=>arr.some(r=>r.present>=0&&r.present<span))
  requireData(data.length===1,'missing or ambiguous swap chain')
  const all=data[0]
  const first=all.findIndex(r=>r.present>=0)
  const after=all.findIndex(r=>r.present>=span)
  requireData(first>0 && after>first && after+1<=all.length,'incomplete Present coverage')
  // Retain nearby events that cross the left edge at display. Reject missing
  // frames and generated/repeated frame types rather than interpolating.
  const before=all.findLastIndex((r,i)=>i<first&&!r.dropped&&r.present+r.lat<0)
  const final=all.findIndex((r,i)=>i>=after&&!r.dropped&&r.present+r.lat>=span)
  requireData(before>=0&&final>=after,'incomplete display coverage')
  const rows=all.slice(first,after)
  const shown=[]
  let discrepancy=0
  for(let i=before;i<=final;i++){
    const r=all[i]
    requireData([0,1,2].includes(r.kind),'unexpected frame type')
    if(i>before){
      const dt=r.present-all[i-1].present
      requireData(dt>0&&Math.abs(dt-r.gap)<.1,'missing or reordered present event')
    }
    if(r.dropped)continue
    requireData(Number.isFinite(r.lat)&&r.lat>=0&&Number.isFinite(r.dur)&&r.dur>0,'missing display timing')
    const at=r.present+r.lat
    if(shown.length){
      const prev=shown.at(-1)
      requireData(at>prev.at,'display order')
      discrepancy=Math.max(discrepancy,Math.abs(at-prev.at-prev.dur))
    }
    shown.push({...r,at})
  }
  const visible=shown.filter(r=>r.at>=0&&r.at<span)
  requireData(visible.length>0 && discrepancy<.25,'display timing mismatch')
  const buckets=Array(seconds).fill(0)
  for(const r of visible)buckets[Math.floor(r.at/1000)]++
  const durations=visible.map(r=>r.dur)
  // A long hold belongs to the old image. The busy time reported for
  // its successor is not the elapsed time between the two display events.
  const held=visible.reduce((a,b)=>b.dur>a.dur?b:a)
  const next=shown[shown.indexOf(held)+1]
  const iso=ms=>new Date(start+Math.round(ms)).toISOString()
  const longestHold={
    startUTC:iso(held.at),endUTC:iso(next.at),durationMs:round(held.dur),
    crossesEnd:next.at>=span,presentDistanceMs:round(next.present-held.present),
    beforeLatencyMs:round(held.lat),afterLatencyMs:round(next.lat),
    nextBusyMs:Number.isFinite(next.busy)&&next.busy>=0?round(next.busy):null
  }
  return {pid,anchorUTC,seconds,sha256:createHash('sha256').update(csv).digest('hex'),
    longestHold,
    clockSkewMs:round(skew),largestTimingDeltaMs:round(discrepancy),
    presents:rows.length,dropped:rows.filter(r=>r.dropped).length,
    visible:visible.length,unclassified:visible.filter(r=>r.kind!==2).length,
    displayedRate:round(visible.length/seconds),minPerSec:Math.min(...buckets),maxPerSec:Math.max(...buckets),
    secondsAtLeast30:buckets.filter(v=>v>=30).length,low1:tailRate(durations,.01),lowPointOne:tailRate(durations,.001),
    displayMs:stats(durations),untilDisplayMs:stats(visible.map(r=>r.lat)),
    gpuBusyMs:stats(rows.map(r=>r.busy).filter(v=>Number.isFinite(v)&&v>=0)),
    note:'Eventos exibidos pelo Windows. Descartes por instante de Present, exibições por instante de tela. Sem prova de imagem única ou latência física.'}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [csv,pid,producer,out]=process.argv.slice(2)
  const p=JSON.parse(fs.readFileSync(producer,'utf8'))
  requireData(p.reachedEnd && p.seconds===120 && p.budget && p.overall.mean.dlssfg_ms===0,'producer window')
  const summary=displayWindow(fs.readFileSync(csv,'utf8'),+pid,p.anchorUTC,p.seconds)
  summary.logSHA256=p.logSHA256
  summary.producerIntervals=p.overall.samples
  fs.writeFileSync(out,JSON.stringify(summary,null,2)+'\n',{flag:'wx'})
  console.log(summary)
}
