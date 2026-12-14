// SPDX-License-Identifier: GPL-3.0-or-later
// Recording, queueing and observed changes are separate facts. ID equality
// alone neither proves overlap nor establishes cross-queue ordering.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import {parseInputs} from './arc-cluster.mjs'

const fields=s=>Object.fromEntries([...s.matchAll(/\b(\w+)=(?:"([^"]*)"|(\S+))/g)].map(m=>[m[1],m[2]??m[3]]))
const number=s=>{if(!/^\d+$/.test(s))throw Error('invalid unsigned value');return BigInt(s)}
const overlaps=(a,b)=>number(a.offset)<number(b.offset)+number(b.len)&&number(b.offset)<number(a.offset)+number(a.len)
const one=a=>a?.length===1?a[0]:null
function relative(a,b) {
  if(!a||!b||a.queue!==b.queue)return 'unknown'
  const diff=number(a.submission)-number(b.submission)||number(a.slot)-number(b.slot)||number(a.marker)-number(b.marker)
  return diff<0n?'before':diff>0n?'after':'same'
}
function sample(line){
  const m=line.match(/tiles=(\[.*?\]) stats=(\[.*\])$/)
  if(!m)throw Error('incomplete grid samples')
  const [tiles,stats]=m.slice(1).map(s=>JSON.parse(s))
  if(tiles.join()!=='0,63,126,127,128,255,509'||stats.length!==7)throw Error('wrong tile positions')
  for(const t of stats){
    if(t.length!==4||!t.every((v,i)=>Number.isInteger(v)&&v>=0&&v<=(i===3?32:384))
      ||Math.abs(t[0]-t[1])>t[2]||t[2]>t[0]+t[1])throw Error('inconsistent grid counters')
  }
  return {tiles,stats}
}
export function writerReport(text){
  const views=[],samples=[],brackets=[],copies=[],submits=new Map(),inputs=[],issues=[]
  const bindings=[],aliases=[]
  for(const line of text.split(/\r?\n/)){
    if(!line.includes('Arc '))continue
    if(line.includes('Arc grid PS binding '))bindings.push(fields(line))
    if(line.includes('Arc grid PS raw view '))aliases.push(fields(line))
    if(line.includes('Arc grid raw slot unavailable'))issues.push('private UAV slot unavailable')
    if(/Arc (writer log truncated|writer bracket limit|writer map failed|light strips limit reached|dispatch window truncated)/.test(line))issues.push(line)
    if(line.includes('Arc cluster inputs window='))inputs.push(parseInputs(line.slice(line.indexOf('Arc cluster inputs window='))))
    if(!line.includes('Arc writer ')&&!line.includes('Arc grid submit '))continue
    const d=fields(line)
    if(line.includes('Arc grid submit ')){
      if(d.queued!=='true'||d.fallback!=='false'||d.replaced!=='false')continue
      const k=d.list+'/'+d.cs
      if(!submits.has(k))submits.set(k,[])
      submits.get(k).push(d)
    }else if(line.includes('Arc writer view '))views.push(d)
    else if(line.includes('Arc writer copy '))copies.push(d)
    else if(line.includes('Arc writer bracket ')){
      if(!d.label||!['list','ordinal','window','id','offset','len'].every(k=>/^\d+$/.test(d[k])))throw Error('invalid bracket')
      brackets.push({...d,...sample(line)})
    }
    else if(line.includes('Arc writer samples ')){
      const cs=d.pipeline?.match(/compute ([a-f0-9]{16})/)?.[1]
      if(!cs)throw Error('unknown sample pipeline')
      samples.push({...d,cs,...sample(line)})
    }
  }
  const submit=d=>one(submits.get(d.list+'/'+d.cs))
  const rows=views.filter(d=>d.cs==='11eeb27c2d15980d'&&d.uav==='false'&&d.user==='4'&&d.slot==='35').map(reader=>{
    const input=one(inputs.filter(i=>i.window===reader.window&&i.list===reader.list))
    const readOrder=submit(reader)
    if(!input?.complete||!readOrder||reader.valid!=='true'||reader.len!=='848640'||reader.fmt!=='42')issues.push('unverified reader '+reader.list)
    const overlapsReader=views.filter(d=>d.window===reader.window&&d.id===reader.id&&d.uav==='true'&&overlaps(reader,d))
    const candidates=overlapsReader.map(view=>{
      const order=submit(view)
      const exact=reader.offset===view.offset&&reader.len===view.len
      const matches=samples.filter(s=>['window','list','cs','id','offset','len'].every(k=>s[k]===view[k]))
      const pair=one(matches)
      const steps=brackets.filter(b=>['window','list','id','offset','len'].every(k=>b[k]===view[k]))
        .sort((a,b)=>Number(number(a.ordinal)-number(b.ordinal)))
      if(steps.length){
        if(!pair||view.cs!=='a7eeed0646be1ab7'||view.slot!=='0'||!exact||view.valid!=='true'||!order)
          issues.push('unverified bracket start '+view.list)
        else {
          let prev=pair
          for(const s of steps){
            if(number(s.ordinal)<=number(prev.ordinal))throw Error('duplicate or backwards capture')
            if(s.stats.some((t,i)=>t[0]!==prev.stats[i][1]))issues.push('unobserved change before '+s.list+'/'+s.ordinal)
            prev=s
          }
          const end=one(samples.filter(s=>s.list===view.list&&s.window===view.window&&s.cs==='7c90a988167650a1'))
          if(!end||relative(order,submit(end))!=='before'||number(end.ordinal)<=number(prev.ordinal)
            ||!prev.label.includes('[compute 7c90a988167650a1]'))issues.push('unverified bracket end '+view.list)
        }
      }
      const source=bindings.filter(b=>b.list===view.list&&b.id===view.id&&b.offset===view.offset&&b.len===view.len)
      const raw=aliases.filter(a=>a.list===view.list&&a.id===view.id)
      if(raw.length){
        const slots=new Set(raw.map(a=>a.index))
        if(raw.length!==source.length||slots.size!==raw.length||source.some((s,i)=>
            s.valid!=='true'||s.format!=='42'||s.elements!=='212160'||!['4','6'].includes(s.slot)
            ||raw[i].slot!==s.slot||!/^\d+$/.test(raw[i].index)||slots.has(s.word)))
          issues.push('inconsistent private grid descriptors '+view.list)
      }
      return {view,order,position:relative(order,readOrder),exact,sampleCount:matches.length,pair,steps,source,raw}
    })
    const writes=copies.filter(d=>d.window===reader.window&&d.dst===reader.id&&overlaps(reader,{offset:d.into,len:d.len}))
    return {reader,readOrder,input,candidates,writes}
  })
  if(!rows.length)issues.push('missing target view')
  for(const b of brackets){
    if(!rows.some(r=>r.candidates.some(c=>c.steps.includes(b))))issues.push('unpaired bracket '+b.list+'/'+b.ordinal)
  }
  return {sha256:createHash('sha256').update(text).digest('hex'),issues,views:views.length,copies:copies.length,samples:samples.length,brackets:brackets.length,bindings,aliases,rows}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const r=writerReport(fs.readFileSync(process.argv[2],'utf8'))
  fs.writeFileSync(process.argv[3],JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log('views',r.views,'copies',r.copies,'samples',r.samples,'issues',r.issues.length)
  for(const row of r.rows){
    console.log('window',row.reader.window,'id',row.reader.id,'offset',row.reader.offset,'candidates',row.candidates.length,'copies',row.writes.length)
    for(const c of row.candidates.slice(0,12))console.log(c.view.cs,c.view.len,c.position,c.exact,c.order?.groups,c.sampleCount,JSON.stringify(c.pair?.stats))
  }
}
