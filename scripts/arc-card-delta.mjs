// SPDX-License-Identifier: GPL-3.0-or-later
// Select intervals by scene landmarks in captured previews, not by their FPS.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {cardTimes} from './arc-card-times.mjs'

const round=x=>+x.toFixed(4)
function summarize(periods) {
  const count=periods.reduce((s,p)=>s+p.frames,0)
  const table=new Map()
  for(const p of periods) {
    if(p.missedPerFrame>0)throw Error('truncated GPU timestamp list')
    for(const x of p.items) {
      const k=JSON.stringify([x.kind,x.queue,x.name])
      const row=table.get(k)??{name:x.name,kind:x.kind,queue:x.queue,n:0,time:0,stretches:0}
      row.n+=p.frames
      row.time+=p.frames*x.ms
      if(x.stretches!=null)row.stretches+=p.frames*x.stretches
      table.set(k,row)
    }
  }
  const metrics=new Map()
  for(const [key,r] of table) {
    const all=r.n===count
    const stats={name:r.name,kind:r.kind,queue:r.queue,coverage:round(r.n/count),full:all,
      listedMeanMs:round(r.time/r.n),stretches:r.kind==='lastStage'?null:round(r.stretches/r.n),
      usPerStretch:r.stretches?round(1000*r.time/r.stretches):null}
    metrics.set(key,stats)
  }
  const avg=key=>periods.every(p=>Number.isFinite(p[key]))?round(periods.reduce((s,p)=>s+p[key]*p.frames,0)/count):null
  return {count,metrics,summary:{start:periods[0].start,end:periods.at(-1).end,periods:periods.length,frames:count,
    graphicsMs:avg('graphicsMs'),computeMs:avg('computeMs'),readbackEstimateMs:avg('readbackEstimateMs')}}
}

export function compareWork(log,a,b,c,d) {
  if(Date.parse(a)<Date.parse(d)&&Date.parse(c)<Date.parse(b))throw Error('overlapping windows')
  const dense=summarize(cardTimes(log,a,b,{detail:true}).periods)
  const ref=cardTimes(log,c,d,{detail:true})
  const light=summarize(ref.periods)
  const matched=[],partial=[]
  for(const k of new Set([...dense.metrics.keys(),...light.metrics.keys()])) {
    const x=dense.metrics.get(k),y=light.metrics.get(k)
    const item={dense:x??null,light:y??null}
    if(x?.full && y?.full)matched.push({...item,delta:round(x.listedMeanMs-y.listedMeanMs)})
    else partial.push(item)
  }
  matched.sort((a,b)=>b.delta-a.delta)
  partial.sort((a,b)=>(b.dense?.listedMeanMs??0)-(a.dense?.listedMeanMs??0))
  return {sha256:ref.logSHA256,requested:[a,b,c,d],dense:dense.summary,light:light.summary,matched,partial,
    note:'Rankings truncados. Diferença só para itens listados em todos os períodos das duas vistas. Trechos são sequências de comandos entre marcadores. Estágios e zonas se sobrepõem. Sem atribuição causal.'}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [file,a,b,c,d,out]=process.argv.slice(2)
  const r=compareWork(fs.readFileSync(file,'utf8'),a,b,c,d)
  fs.writeFileSync(out,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log(r.dense,r.light)
  for(const kind of ['work','lastStage','interval'])
    for(const x of r.matched.filter(t=>t.dense.kind===kind).slice(0,6))
      console.log(x.dense.name,x.dense.listedMeanMs,x.light.listedMeanMs,x.delta,x.dense.stretches,x.light.stretches)
  console.log('partial',r.partial.length)
}
