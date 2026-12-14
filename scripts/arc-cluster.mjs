// SPDX-License-Identifier: GPL-3.0-or-later
// Compare observed summaries on the same resource. Do not infer a complete
// write history from a pipeline name, a heap index or adjacent log lines.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {maskReport,validateVolume} from './arc-mask.mjs'
const fields=l=>Object.fromEntries([...l.matchAll(/\b(\w+)=(?:"([^"]*)"|(\S+))/g)].map(m=>[m[1],m[2]??m[3]]))
function push(map,k,v){
  if(!map.has(k))map.set(k,[])
  map.get(k).push(v)
}
function single(a){return a?.length===1?a[0]:null}
const cmp=(a,b)=>BigInt(a)<BigInt(b)?-1:BigInt(a)>BigInt(b)?1:0
export function parseInputs(s){
  const m=s.match(/^Arc cluster inputs window=(\d+) list=(\d+) ordinal=(\d+) maps=(\[.*?\]) grid=(true|false) dims=(?:Some\((\[.*?\])\)|None) sides=(\[.*?\]) tiles=(\[.*?\]) gates=(\[.*?\]) selected=(\[.*\])$/)
  if(!m)throw Error('invalid lighting inputs')
  const [,window,list,ordinal]=m, maps=JSON.parse(m[4]),grid=m[5]==='true',dims=m[6]?JSON.parse(m[6]):null
  const [sides,tiles,gates,selected]=m.slice(7).map(x=>JSON.parse(x))
  const counts=(x,n,max)=>Array.isArray(x)&&x.length===n&&x.every(v=>Number.isSafeInteger(v)&&v>=0&&v<=max)
  if(!Array.isArray(maps)||maps.length!==3||maps.some(x=>typeof x!=='boolean')||dims&&!counts(dims,2,0xffffffff))throw Error('invalid source')
  if(!Array.isArray(sides)||sides.length!==2||!counts(tiles,30,17)||!counts(gates,30,272)||!counts(selected,30,272))throw Error('invalid grid')
  for(const [i,v] of sides.entries()){
    const n=i?382:128
    if(!counts(v,7,n*16*32))throw Error('invalid side')
    const [occupied,words,enabled,oob,hit,range,reversed]=v
    if(occupied>n||words<occupied||words>occupied*384||enabled>n*16||oob>enabled*32||hit>enabled||range>hit||reversed>enabled)throw Error('inconsistent lighting inputs')
    if((!grid&&occupied)||(!maps[2]&&enabled)||((!grid||!dims)&&(oob||hit))||(!maps.every(Boolean)&&(range||reversed)))throw Error('unmeasured input')
  }
  for(const [values,k] of [[tiles,0],[gates,2],[selected,5]]){
    if(values.reduce((a,b)=>a+b,0)!==sides[0][k]+sides[1][k])throw Error('inconsistent columns')
  }
  return {window,list,ordinal,maps,grid,dims,sides,tiles,gates,selected,complete:maps.every(Boolean)&&grid&&dims!==null}
}
export function clusterReport(text){
  const mask=maskReport(text)
  const inputs=new Map()
  const submissions=new Map(),targets=new Map(),pairs=new Map(),tables=[],issues=[]
  for(const line of text.split(/\r?\n/)){
    if(/Arc (cluster read failed|dispatch window truncated|HDR bound limit|HDR map failed)/.test(line))issues.push(line)
    if(line.includes('Arc HDR order ')){
      const {list,submission,queue,slot}=fields(line)
      push(submissions,list,{submission,queue,slot})
    }
    if(!line.includes('Arc cluster '))continue
    const s=line.slice(line.indexOf('Arc cluster ')),d=fields(s)
    if(s.startsWith('Arc cluster inputs missing'))issues.push(s)
    else if(s.startsWith('Arc cluster inputs ')){
      const row=parseInputs(s)
      const key=[row.window,row.list,row.ordinal].join('/')
      if(inputs.has(key))throw Error('duplicate lighting inputs')
      inputs.set(key,row)
    }
    if(s.startsWith('Arc cluster consumer '))push(targets,[d.list,d.ps,d.word].join('/'),d.id)
    if(/^Arc cluster (surface|buffer) /.test(s))tables.push(d)
    if(!s.startsWith('Arc cluster volume '))continue
    const data=s.match(/sides=(\[.*?\]) occupied=(\[.*?\]) edges=(\[.*\])$/)
    const cs=d.pipeline?.match(/compute ([a-f0-9]{16})/)?.[1]
    if(!data||!cs||!['0','1'].includes(d.phase)||![d.window,d.list,d.ordinal,d.id].every(v=>/^\d+$/.test(v)))throw Error('invalid volume event')
    const [sides,occupied,edges]=data.slice(1).map(s=>JSON.parse(s))
    validateVolume(13,sides,occupied,edges)
    const {window,list,ordinal,id}=d
    const key=[window,list,ordinal,id].join('/')
    if(!pairs.has(key))pairs.set(key,{window,list,ordinal,id,cs})
    const pair=pairs.get(key),side=d.phase==='0'?'before':'after'
    if(pair[side]||pair.cs!==cs)throw Error('ambiguous volume event')
    pair[side]={sides,occupied,edges}
  }
  const rows=[]
  for(const p of pairs.values()){
    const order=single(submissions.get(p.list))
    if(!p.before||!p.after||!order){issues.push('missing pair or order on '+p.list);continue}
    const readers=[]
    for(const r of mask.rows){
      const [window,list]=r.id.split('/')
      if(!r.active||!r.matched||!r.paired||r.depth!==13||window!==p.window)continue
      const owner=single(targets.get([list,r.ps,r.word].join('/')))
      if(owner!==p.id||order.queue!==r.paired.queue)continue
      if((cmp(order.submission,r.paired.submission)||cmp(order.slot,r.paired.slot))>=0)continue
      const equal=['sides','occupied','edges'].every(k=>JSON.stringify(r[k])===JSON.stringify(p.after[k]))
      readers.push({id:r.id,ps:r.ps,sameSummary:equal})
    }
    const key=[p.window,p.list,p.ordinal].join('/')
    const observed=inputs.get(key)
    if(observed){
      if(p.cs!=='11eeb27c2d15980d')throw Error('wrong input pipeline')
      if(!observed.complete)issues.push('incomplete inputs on '+p.list)
      inputs.delete(key)
    }
    rows.push({...p,...order,readers,inputs:observed})
  }
  if(inputs.size)issues.push('unpaired lighting inputs')
  if(!rows.length)issues.push('no ordered volume pairs')
  return {sha256:mask.sha256,issues:[...issues,...mask.warnings],missing:mask.missing,tables,rows,unpairedInputs:[...inputs.values()]}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const r=clusterReport(fs.readFileSync(process.argv[2],'utf8'))
  fs.writeFileSync(process.argv[3],JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log('issues',r.issues.length,'missing',r.missing.length,'tables',r.tables.length)
  for(const p of r.rows)console.log(p.window,p.list,p.submission,p.cs,p.id,JSON.stringify(p.before.sides),JSON.stringify(p.after.sides),'readers',p.readers.length,'same',p.readers.filter(x=>x.sameSummary).length)
}
