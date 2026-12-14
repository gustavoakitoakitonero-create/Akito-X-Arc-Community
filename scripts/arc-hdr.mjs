// SPDX-License-Identifier: GPL-3.0-or-later
// Pair completed strip readbacks with submitted command lists. Neither
// logging order nor a pipeline name by itself establishes execution order.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
export function orderedSteps(log) {
  const sent=new Map(), steps=[], issues=[]
  for(const line of log.split(/\r?\n/)){
    if(/Arc (HDR map failed|HDR bound limit|dispatch window truncated|light strips (limit|unsupported|skipped))/.test(line))issues.push(line)
    if(line.includes('Arc HDR order ')){
      const m=line.match(/Arc HDR order window=(\d+) submission=(\d+) queue=(\d+) slot=(\d+) list=(\d+)$/)
      if(!m)throw Error('malformed order')
      const [,present,submission,queue,slot,list]=m
      if(!sent.has(list))sent.set(list,[])
      sent.get(list).push({present,submission,queue,slot:+slot})
    }
    if(!line.includes('Arc HDR step '))continue
    const m=line.match(/Arc HDR step window=(\d+) list=(\d+) ordinal=(\d+) owner=(\d+) kind="?(\w+)"? changed=(\[.*?\]) invalid=(\[.*?\]) rgb=(\[.*\]) pipeline=(.*)$/)
    if(!m)throw Error('malformed step')
    const [,record,list,ordinal,owner,kind,c,inv,values,pipeline]=m
    const changed=JSON.parse(c), invalid=JSON.parse(inv)
    const rgb=JSON.parse(values.replace(/Some\((\[[\d.eE+, -]+\])\)/g,'$1').replace(/\bNone\b/g,'null'))
    const four=v=>Array.isArray(v)&&v.length===4&&v.every(n=>Number.isSafeInteger(n)&&n>=0&&n<=512)
    if(!four(invalid)||changed.length!==2||!changed.every(x=>four(x)&&x[2]+x[3]<=64&&x[2]<=x[0]&&x[3]<=x[1]))throw Error('bad counts')
    if(rgb.length!==4||rgb.some((x,i)=>invalid[i]===512?x!==null:!Array.isArray(x)||x.length!==3||x.some(v=>!Number.isFinite(v)||v<0||v>131008)))throw Error('bad fp16')
    const before=rgb.map(x=>x?.[0]??null),after=rgb.map(x=>x?.[1]??null)
    steps.push({record,list,ordinal:+ordinal,owner,kind,pipeline,changed,invalid,before,after})
  }
  if(!steps.length)throw Error('no HDR data')
  const rows=[],skipped=[]
  for(const s of steps){
    const order=sent.get(s.list)
    if(order?.length!==1){skipped.push(s);continue}
    rows.push({...order[0],...s})
  }
  const cmp=(a,b)=>BigInt(a)<BigInt(b)?-1:BigInt(a)>BigInt(b)?1:0
  rows.sort((a,b)=>cmp(a.queue,b.queue)||cmp(a.submission,b.submission)||a.slot-b.slot||a.ordinal-b.ordinal||cmp(a.owner,b.owner))
  const last=new Map()
  for (const s of rows) {
    const k=s.queue+'/'+s.owner,prev=last.get(k)
    if(prev&&prev.list===s.list&&prev.ordinal===s.ordinal)throw Error('duplicate step')
    s.gap=prev?s.before.some((n,i)=>n!==prev.after[i]):null
    last.set(k,s)
  }
  return {sha256:createHash('sha256').update(log).digest('hex'),issues,skipped,rows}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const r=orderedSteps(fs.readFileSync(process.argv[2],'utf8'))
  fs.writeFileSync(process.argv[3],JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log(r.rows.length,'ordered,',r.skipped.length,'ambiguous,',r.issues.length,'warnings')
  const fmt=v=>v.map(n=>n?.toFixed(4)??'?').join('/')
  for(const s of r.rows)if(s.gap!==false||s.changed.some(a=>a.some(Boolean)))console.log(s.queue,s.submission,s.slot,s.list,s.ordinal,s.owner,s.kind,s.pipeline,s.gap?'gap':'',fmt(s.before),'=>',fmt(s.after))
}
