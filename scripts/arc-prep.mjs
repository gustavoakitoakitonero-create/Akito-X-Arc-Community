// SPDX-License-Identifier: GPL-3.0-or-later
// Wall time from submission records, not GPU time. Uses the same complete
// UTC interval window and SHA as arc-load. Never impute missing records.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {loadBands} from './arc-load.mjs'

const names='early spans watch plan steps prelude copyback flush snapshot pieces textures objects upload heap mappings card'.split(' ')
const phase='Arc prep v1 '
const hitch='host: hitch: frame interval exceeded threshold '
const header=/^dt_us=(\d+) prep_us=(\d+) gpu_us=(\d+) thin_us=(\d+) draws=(\d+) submits=(\d+) lists=(\d+) stages=\[([\d, ]+)\]$/
const round=x=>+x.toFixed(4)
function aggregate(rows){
  if(!rows.length)return null
  const mean=f=>round(rows.reduce((a,r)=>a+f(r),0)/rows.length)
  const stages=names.map((name,i)=>[name,mean(r=>r.stages[i]/1000)])
  return {count:rows.length,dtMs:mean(r=>r.dt/1000),draws:mean(r=>r.draws),prepMs:mean(r=>r.prep/1000),
    gpuWaitMs:mean(r=>r.gpu/1000),thinWaitMs:mean(r=>r.thin/1000),submits:mean(r=>r.submits),lists:mean(r=>r.lists),
    stageMs:Object.fromEntries(stages.sort((a,b)=>b[1]-a[1]))}
}

export function prepReport(text,start,seconds=120,clock='hitch'){
  if(!start)throw Error('explicit start required')
  const baseline=loadBands(text,seconds,start,clock)
  const from=Date.parse(start), to=from+seconds*1000
  const rows=[]
  let pending
  for(const l of text.split(/\r?\n/)){
    if(l.includes(phase)){
      if(pending)throw Error('unpaired preparation sample')
      pending=l
      continue
    }
    if(!l.includes(hitch))continue
    const t=Date.parse(l.split(' ',1)[0])
    const sample=pending
    pending=undefined
    const observed=clock==='prep'?Date.parse(sample?.split(' ',1)[0]):t
    if(observed<from||observed>=to)continue
    if(!sample)throw Error('missing preparation sample')
    const m=sample.slice(sample.indexOf(phase)+phase.length).match(header)
    if(!m)throw Error('invalid preparation format')
    const [dt,prep,gpu,thin,draws,submits,lists]=m.slice(1,8).map(Number)
    const stages=m[8].split(',').map(v=>/^ *\d+$/.test(v)?Number(v):NaN)
    if(stages.length!==names.length||![dt,prep,gpu,thin,draws,submits,lists,...stages].every(Number.isSafeInteger)
       ||stages.reduce((a,b)=>a+b,0)!==prep)throw Error('stage accounting mismatch')
    const h=Object.fromEntries([...l.matchAll(/\b([a-z_]+)=([\d.]+)/g)].map(([,k,v])=>[k,+v]))
    const lag=t-Date.parse(sample.split(' ',1)[0])
    if(!(lag>=0&&lag<=100)||draws!==h.draws||
       [[dt,h.dt_ms],[prep,h.prep_ms],[gpu,h.gpu_wait_ms],[thin,h.thin_wait_ms]].some(([us,ms])=>!(Math.abs(us-ms*1000)<=50.001)))
      throw Error('mismatched frame timing')
    rows.push({dt,prep,gpu,thin,draws,submits,lists,stages,miss:h.dt_ms>1000/30,wait:h.gpu_wait_ms})
  }
  const slow=rows.filter(x=>x.miss)
  if(rows.length!==baseline.overall.samples||slow.length!==baseline.budget.overBudget30.dt_ms)throw Error('window mismatch')
  return {anchorUTC:start,seconds,clock,maxLagMs:baseline.maxLagMs,logSHA256:baseline.logSHA256,zeroDraws:baseline.budget.zeroDraws,
    all:aggregate(rows),within:aggregate(rows.filter(x=>!x.miss)),
    lateBelow1:aggregate(slow.filter(x=>x.wait<1)),lateFrom1to8:aggregate(slow.filter(x=>x.wait>=1&&x.wait<8)),
    lateAtLeast8:aggregate(slow.filter(x=>x.wait>=8)),tail:aggregate(rows.slice().sort((a,b)=>b.dt-a.dt).slice(0,Math.ceil(rows.length/100)))}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [file,out,start,sec,clock]=process.argv.slice(2)
  const report=prepReport(fs.readFileSync(file,'utf8'),start,Number(sec??120),clock)
  fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n',{flag:'wx'})
  for(const group of ['all','within','lateBelow1','lateFrom1to8','lateAtLeast8','tail']){
    const r=report[group]
    if(r)console.log(group,r.count,r.prepMs,Object.entries(r.stageMs).slice(0,5))
  }
}
