// SPDX-License-Identifier: GPL-3.0-or-later
// Offline only. Never join a title clock to a display event as an identity.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {analyze} from './arc-rgb-stages.mjs'
export function correlate(log,r=analyze(log)){
  const out=new Map(),arr=[]
  for(const line of log.split('\n')){
    if(!line.includes('Arc RGB order'))continue
    const m=line.replace(/\x1b\[[\d;]*m/g,'').match(/Arc RGB order stage="output" pair=(\d+) clock=(\d+) list=(\d+) prefix=(\d+) recorded=(\d+) submitted=(None|Some\((\d+)\))/)
    if(!m)continue
    const [pair,clock,list,prefix,recorded]=m.slice(1,6).map(Number)
    if(![pair,clock,list,prefix,recorded].every(Number.isSafeInteger))throw Error('Número inválido')
    out.set(pair,out.has(pair)?null:{pair,clock,list,prefix,recorded,submitted:m[6]==='None'?null:+m[7]})
  }
  for(const v of out.values())if(v && v.submitted!==null)arr.push(v)
  if(arr.length!==r.orders.output.calls-r.orders.output.unresolved)throw Error('Cobertura de submissões incompleta')
  const other=arr.filter(v=>![3,20,26].includes(v.submitted))
  const events=r.events.map(e=>{
    const v=e.stage==='scene'?null:out.get(e.id)
    const paired=v&&v.clock===e.clock&&e.binding?.list===v.list?v:null
    const around=other.filter(u=>Math.abs(u.clock-e.clock)<=2)
    return {stage:e.stage,clock:e.clock,id:e.id,green:e.greenSpike||e.tint.length>=4||e.green.length>=4,
      dark:e.dark.length>=4,runs:e.runs,paired,otherWithinTwoClocks:around}
  })
  return {sha256:r.sha256,observed:arr.length,other:other.length,
    inputPairsOnOther:events.filter(e=>e.stage==='input'&&e.paired&&other.includes(e.paired)).length,
    nearby:events.filter(e=>e.otherWithinTwoClocks.length).length,
    outputRead:r.orders.output.withRead,events,otherLayouts:other,
    note:'Layout estimado pelo rastreador, sem confirmação do driver. Vizinhança temporal e eventos visuais são pistas. Uma leitura parcial não comprova exibição.'}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [src,dst]=process.argv.slice(2)
  const r=correlate(fs.readFileSync(src,'utf8'))
  fs.writeFileSync(dst,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log({...r,events:r.events.length,otherLayouts:undefined,note:undefined})
}
