// SPDX-License-Identifier: GPL-3.0-or-later
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'

const ids=['512416d975ace48b','5b6eed17c131f881','4a05640ec16718ad']
const uploadKeys='frames heap heap_bytes objects objects_bytes taken taken_bytes pieces pieces_bytes lists signals checked queued_waits'.split(' ')
const check=(ok,why)=>{if(!ok)throw Error(why)}
const round=x=>Number.isFinite(x)?+x.toFixed(6):null
const sum=(a,k)=>a.reduce((s,x)=>s+x[k],0)
function fields(text,keys) {
  const values=text.trim().split(/\s+/)
  check(values.length===keys.length,'counter count')
  return Object.fromEntries(keys.map((key,i)=>{
    const [name,value,...rest]=values[i].split('=')
    check(name===key && !rest.length && (key==='program'?ids.includes(value):/^\d+$/.test(value)&&Number.isSafeInteger(+value)),'bad '+key)
    return [key,key==='program'?value:+value]
  }))
}

export function measure(log,producer) {
  const hash=createHash('sha256').update(log).digest('hex')
  const start=Date.parse(producer.anchorUTC),end=start+1000*producer.seconds
  check(hash===producer.logSHA256&&producer.reachedEnd&&end>start&&producer.overall.mean.dlssfg_ms===0,'source')
  const groups=[],copies=[]
  for(const line of log.split('\n')){
    const m=line.match(/\bArc (pair|pairs|uploads) (.+)/)
    if(!m)continue
    const t=Date.parse(line.split(' ')[0])
    check(Number.isFinite(t),'time')
    if(m[1]==='uploads'){
      const c=fields(m[2],uploadKeys)
      check(c.frames>0&&(!copies.length||t>copies.at(-1).t),'copy window')
      copies.push({...c,t})
    }else if(m[1]==='pairs'){
      const base=['block','frames','skipped','heaps','mask']
      const g=m[2].includes(' rate=')?
        fields(m[2],[...base,'rate','withheld','recycled','pressure']):
        {...fields(m[2],base),rate:1,withheld:0,recycled:0,pressure:0}
      check([1,64].includes(g.rate)&&(!groups.length||groups[0].rate===g.rate)&&
        (g.rate!==1||g.withheld===0)&&g.pressure<=1,'sampling policy')
      check(g.block===groups.length&&g.mask<=3&&g.frames>0&&g.heaps<=64&&(!groups.length||t>groups.at(-1).t),'header')
      groups.push({...g,t,rows:new Map()})
    }else{
      const p=fields(m[2],'block queue program hz valid indirect zero invalid ticks peak'.split(' '))
      const g=groups.at(-1),key=p.queue+'-'+p.program
      check(g&&g.block===p.block&&p.queue<2&&(g.mask&(1<<p.queue))&&!g.rows.has(key),'orphan or duplicate')
      check(p.hz>0&&p.zero<=p.valid&&p.indirect<=p.valid&&p.ticks>=p.peak&&
        (p.valid>p.zero?p.peak>0&&p.ticks<=p.peak*(p.valid-p.zero):p.ticks===0),'invalid pair')
      g.rows.set(key,p)
    }
  }
  const select=series=>{
    const a=series.filter(g=>g.t>=start&&g.t<end)
    check(a.length>=2,'coverage')
    return {first:a[0].t,last:a.at(-1).t,seconds:(a.at(-1).t-a[0].t)/1000,rows:a.slice(1)}
  }
  const {rows,seconds}=select(groups),up=select(copies)
  const intervals=sum(rows,'frames'),uploadIntervals=sum(up.rows,'frames')
  const series=[]
  for(const q of [0,1])for(const program of ids){
    const items=rows.filter(g=>g.mask&(1<<q)).map(g=>g.rows.get(q+'-'+program))
    if(!items.length)continue
    check(items.every(p=>p&&p.hz===items[0].hz),'missing row or clock change')
    const count=sum(items,'valid'),hz=items[0].hz,ticks=sum(items,'ticks')
    check(Number.isSafeInteger(ticks),'overflow')
    series.push({q,program,hz,count,indirect:sum(items,'indirect'),invalid:sum(items,'invalid'),zero:sum(items,'zero'),
      observedMsPerInterval:round(ticks*1000/hz/intervals),usPerPair:round(ticks*1e6/hz/count),
      peakMs:round(Math.max(...items.map(v=>v.peak))*1000/hz)})
  }
  check(series.some(s=>s.count>0),'no retired pairs')
  const rates=Object.fromEntries(uploadKeys.slice(1).map(k=>[k,round(sum(up.rows,k)/uploadIntervals)]))
  return {logSHA256:hash,anchorUTC:producer.anchorUTC,blocks:rows.length,seconds,intervals,
    recordingStride:rows[0].rate,withheld:sum(rows,'withheld'),recycled:sum(rows,'recycled'),
    pressureReports:sum(rows,'pressure'),skipped:sum(rows,'skipped'),peakHeaps:Math.max(...rows.map(x=>x.heaps)),series,
    uploads:{seconds:up.seconds,intervals:uploadIntervals,blocks:up.rows.length,perInterval:rates},
    note:'Only completed timestamp pairs from retired lists in whole reporting blocks. No cross-queue sums, no extrapolation for skipped work. COPY counters count submitted work and waits, not queue durations.'}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  console.log(JSON.stringify(measure(fs.readFileSync(process.argv[2],'utf8'),JSON.parse(fs.readFileSync(process.argv[3],'utf8'))),null,2))
}
