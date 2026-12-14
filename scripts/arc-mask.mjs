// SPDX-License-Identifier: GPL-3.0-or-later
// Only a resolved record AND the same live staged word are strong evidence.
// Do not classify unobserved slices as empty or zero-count draws as work.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {orderedSteps} from './arc-hdr.mjs'
const shaders=['48e74d16cbfa45e3','a944b2f732760372','21e71a8255a23fba','1cd9bc634417a981']
function check(v,n){
  if(!Array.isArray(v)||v.length!==n||v.some(x=>!Number.isSafeInteger(x)||x<0))throw Error('invalid mask vector')
}
export function validateVolume(depth,sides,occupied,edges){
  check(occupied,30)
  if(depth<1||depth>13||sides.length!==2||edges.length!==4||occupied.some(n=>n>272))throw Error('invalid dimensions')
  sides.forEach((s,i)=>{
    check(s,9)
    const [total,sentinel,zero,inverted,valid,observed,active,bits,out]=s
    if(total!==[2048,6112][i]||sentinel+inverted+valid!==total||valid!==observed+out||
      zero>valid||active>valid||bits<active||bits>active*32*(depth-1))throw Error('inconsistent counts')
  })
  if(occupied.reduce((sum,n)=>sum+n,0)!==sides[0][6]+sides[1][6])throw Error('inconsistent columns')
  for(const e of edges){
    check(e,4)
    if(e[0]+e[1]>8||e[0]+e[2]>8||e[2]>e[3]||e[3]>e[2]*32*(depth-1))throw Error('invalid edge')
  }
}
export function maskReport(text){
  const hdr=orderedSteps(text)
  const records=new Map(),bindings=new Map(),warnings=[],rows=[],duplicates=new Set()
  for(const l of text.split(/\r?\n/)){
    if(l.includes('Arc light mask ')&&!/Arc light mask (window=|binding )/.test(l))warnings.push(l)
    const a=l.match(/Arc args landed window=(\d+) list=(\d+) slot=(\d+) kind=0 .* enabled=(true|false) words=(\d+),(\d+),\d+ pipeline=.*pixel ([0-9a-f]+)/)
    if(a&&shaders.includes(a[7])){
      const id=a.slice(1,4).join('/')
      if(records.has(id))throw Error('duplicate draw')
      records.set(id,{id,ps:a[7],vertices:+a[5],instances:+a[6],active:a[4]==='true'&&+a[5]>0&&+a[6]>0})
    }
    if(l.includes('Arc light mask binding ')){
      const b=l.match(/Arc light mask binding list=(\d+) ps="?(\w+)"? root=(\d+) word=(\d+) matched=(true|false) view_format=(\d+) dim=(\d+) mip=(\d+) width=(\d+) height=(\d+) depth=(\d+) format=(\d+) dimension=(\d+) last=(.*)$/)
      if(!b)throw Error('malformed binding')
      const k=[b[1],b[2],b[4]].join('/')
      if(bindings.has(k)&&bindings.get(k)!==b[0])throw Error('ambiguous binding')
      bindings.set(k,b[0])
    }
  }
  for(const l of text.split(/\r?\n/)){
    if(!l.includes('Arc light mask window='))continue
    const m=l.match(/Arc light mask window=(\d+) list=(\d+) slot=(\d+) vertices=(\d+) instances=(\d+) ps=(\w+) word=(\d+) matched=(true|false) depth=(\d+) sides=(\[.*?\]) occupied=(\[.*?\]) edges=(\[.*\])$/)
    if(!m)throw Error('malformed mask')
    const id=m.slice(1,4).join('/'), a=records.get(id)
    if(!a||a.ps!==m[6]||a.vertices!==+m[4]||a.instances!==+m[5]||duplicates.has(id))throw Error('unmatched draw')
    duplicates.add(id)
    const b=bindings.get([m[2],a.ps,m[7]].join('/'))
    if(!b||!b.includes('matched='+m[8]+' '))throw Error('unmatched binding')
    const sides=JSON.parse(m[10]),occupied=JSON.parse(m[11]),edges=JSON.parse(m[12]),depth=+m[9]
    validateVolume(depth,sides,occupied,edges)
    const chain=hdr.rows.filter(s=>s.record===m[1]&&s.list===m[2]&&s.kind==='indirect_rt'&&s.pipeline.includes('pixel '+a.ps))
    const paired=chain.length===1?chain[0]:null
    rows.push({...a,word:+m[7],matched:m[8]==='true',depth,sides,occupied,edges,paired})
  }
  return {sha256:hdr.sha256,bindings:[...bindings.values()],warnings,missing:[...records.values()].filter(a=>a.active&&!duplicates.has(a.id)),rows}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const r=maskReport(fs.readFileSync(process.argv[2],'utf8'))
  fs.writeFileSync(process.argv[3],JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log('bindings',r.bindings.length,'missing',r.missing.length,'warnings',r.warnings.length)
  for(const row of r.rows.filter(x=>x.active))console.log(row.id,row.ps,row.matched,row.sides,row.occupied,row.edges,'HDR',row.paired?.ordinal)
}
