// SPDX-License-Identifier: GPL-3.0-or-later
// Compare only nonempty GS rectangle draws. Keep missing observations explicit.
// Times from CPU relay_wait are overlapping CPU waits, not GPU timestamps.
import {argsReport} from './arc-args.mjs'
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'

export function stripsReport(s,start,end){
  if(!(Number.isFinite(start)&&Number.isFinite(end)&&start<end))throw Error('invalid time range')
  const lines=s.split(/\r?\n/),args=argsReport(s)
  const rows=args.rows.filter(r=>r.enabled&&r.kind===0&&r.rect==='GeometryShader'&&r.instances>0&&r.words[0])
  const key=(win,l,i)=>[win,l,i].join('/')
  const map=new Map(rows.map(r=>[key(r.record,r.list,r.slot),r]))
  const strip=[], msg=[], hdr=new Map()
  for(const l of lines){
   if(l.includes('Arc HDR bands ')){
     const h=l.match(/Arc HDR bands window=(\d+) list=(\d+) slot=(\d+) invalid=(\[[\d, ]+\]) rgb=(\[.*\])$/)
     if(!h)throw Error('invalid HDR log')
     const k=key(...h.slice(1,4))
     if(hdr.has(k))throw Error('duplicate HDR sample')
     const invalid=JSON.parse(h[4])
     const rgb=JSON.parse(h[5].replace(/Some\((\[[\d.eE+, -]+\])\)/g,'$1').replace(/\bNone\b/g,'null'))
     if(invalid.length!==4||rgb.length!==4||invalid.some(x=>!Number.isInteger(x)||x<0||x>512)||
       rgb.some((v,i)=>invalid[i]===512?v!==null:
        !Array.isArray(v)||v.length!==3||v.some(n=>!Number.isFinite(n)||n<0||n>131008)))
       throw Error('invalid HDR aggregate')
     hdr.set(k,{invalid,rgb})
     continue
   }
   if(!l.includes('Arc light strip'))continue
   const m=l.match(/Arc light strips window=(\d+) list=(\d+) slot=(\d+) stage="([\da-f]+)" vertices=(\d+) instances=(\d+) format=(\d+) upper=\[(\d+), (\d+), (\d+), (\d+)\] lower=\[(\d+), (\d+), (\d+), (\d+)\]/)
   if(!m){
     if(l.includes('Arc light strips window='))throw Error('invalid strip record')
     msg.push(l);continue
   }
   const k=key(...m.slice(1,4)), a=map.get(k)
   if(!a||a.stage!==m[4]||a.words[0]!==+m[5]||a.instances!==+m[6])throw Error('args mismatch '+k)
   const upper=m.slice(8,12).map(Number),lower=m.slice(12,16).map(Number)
   for(const h of [upper,lower])if(h[0]>512||h[1]>512||h[2]+h[3]>64)throw Error('out of bounds')
   const owner=l.slice(m.index+m[0].length)
   if(owner&&!/^ target_id=[1-9]\d*$/.test(owner))throw Error('invalid target identity')
   strip.push({k,vertices:+m[5],instances:+m[6],format:+m[7],upper,lower,pipeline:a.pipeline,
     target:owner?owner.split('=')[1]:null})
   map.delete(k)
  }
  const groups={}
  for(const r of strip) {
   if(hdr.has(r.k)){
     if(r.format!==10)throw Error('unexpected HDR format')
     r.hdr=hdr.get(r.k)
     hdr.delete(r.k)
   }
   const k=r.vertices+'-'+r.format
   const group=groups[k]??={count:0,wrote:0,upper:[0,0,0,0],lower:[0,0,0,0]}
   group.count++
   if([...r.upper,...r.lower].some(Boolean))group.wrote++
   for(const side of ['upper','lower']) r[side].forEach((n,i)=>group[side][i]+=n)
  }
  if(hdr.size)throw Error('unmatched HDR sample')
  const relay=relayReport(s,start,end)
  if(!strip.length && !msg.length && !lines.some(l=>l.includes('Arc tile views ')))throw Error('strip probe not observed')
  return {...relay,msg,strip,missing:[...map.keys()],groups}
}

// Performance passes do not need GPU copies or the arguments probe.
export function relayReport(s,start,end){
  if(!(Number.isFinite(start)&&Number.isFinite(end)&&start<end))throw Error('invalid time range')
  const lines=s.split(/\r?\n/)
  const sum=(rows,fn)=>rows.reduce((s,r)=>s+fn(r),0)
  const periods=[],denominators=[]
  let prev,interval,phase
  const phases=lines.some(l=>l.includes('Arc list phases '))
  for(const line of lines){
   const t=Date.parse(line.split(' ')[0])
   if(line.includes('times between presents over')) interval=Number(line.match(/over (\d+) frames/)[1])
   if(line.includes('submit ahead (LARP_SUBMIT_AHEAD), a frame over')&&t>=start&&t<end){
     const n=Number(line.match(/over (\d+) frames/)[1])
     denominators.push({n,interval})
     if(n!==interval)throw Error('window mismatch')
   }
   if(line.includes('Arc list phases ')){
     const m=line.match(/Arc list phases frames=(\d+) waits=(\d+) pending_ms=([\d.]+) landing_ms=([\d.]+) wake_ms=([\d.]+) other_ms=([\d.]+) unknown_ms=([\d.]+)$/)
     if(!m||phase||!Number.isFinite(t)||m.slice(1).some(v=>!Number.isFinite(+v)))throw Error('invalid phase sample')
     const [frames,waits,pending_ms,landing_ms,wake_ms,other_ms,unknown_ms]=m.slice(1).map(Number)
     phase={t,frames,waits,pending_ms,landing_ms,wake_ms,other_ms,unknown_ms}
     continue
   }
   if(!line.includes('Arc relay waits frames='))continue
   const r=Object.fromEntries([...line.matchAll(/\b(\w+)=([\d.]+)/g)].map(([,k,v])=>[k,Number(v)]))
   const fields=['frames','total_ms','sync_ms','value_ms','stale_ms','read_ms','run_ms','list_limit_ms','fence_ms']
   if(!Number.isFinite(t)||t<=prev||fields.some(k=>!Number.isFinite(r[k]))||!Number.isSafeInteger(r.frames)||r.frames<1)throw Error('invalid relay interval')
   // Only later cores distinguish the list watermark from card_results_low.
   if(!Object.hasOwn(r,'results_ms')){
     r.combined_capacity_ms=r.list_limit_ms
     delete r.list_limit_ms
   }else if(!Number.isFinite(r.results_ms))throw Error('invalid result capacity')
   if(phases){
     if(!phase||phase.frames!==r.frames||phase.t>t||t-phase.t>100||!Number.isFinite(r.list_limit_ms))throw Error('unpaired phase sample')
     const {t:phaseTime,...values}=phase
     Object.assign(r,values)
     phase=undefined
   }
   if(prev>=start&&t<=end)periods.push({...r,time:new Date(t).toISOString()})
   prev=t
  }
  const n=sum(periods,r=>r.frames)
  if(!n)throw Error('missing waits')
  if(periods.some(x=>Object.hasOwn(x,'results_ms')!==Object.hasOwn(periods[0],'results_ms')))throw Error('mixed telemetry formats')
  const means=Object.fromEntries(Object.keys(periods[0]).filter(k=>k.endsWith('_ms')).map(k=>[k,+(sum(periods,x=>x[k]*x.frames)/n).toFixed(4)]))
  // A wait can cross the reporting boundary between the older atomic
  // counters and the separate phase sample. Report the residual explicitly.
  const waits=phases?sum(periods,x=>x.waits):null
  if(phases)means.outside_ms=+(means.list_limit_ms-means.pending_ms-means.landing_ms-means.wake_ms-means.other_ms-means.unknown_ms).toFixed(4)
  return {sha256:createHash('sha256').update(s).digest('hex'),denominators,n,means,periods,waits}
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
 const [file,out,start,seconds='120',mode='strips']=process.argv.slice(2)
 if(!['strips','relay'].includes(mode))throw Error('unknown report type')
 const t=Date.parse(start)
 const r=(mode==='relay'?relayReport:stripsReport)(fs.readFileSync(file,'utf8'),t,t+1000*Number(seconds))
 fs.writeFileSync(out,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
 if(mode==='strips')console.log(r.strip.length,r.missing.length,r.groups,r.msg.slice(0,5))
 console.log('relay',r.n,r.periods.length,r.means,'denominators',r.denominators.length)
}
