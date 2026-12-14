// SPDX-License-Identifier: GPL-3.0-or-later
// Input arguments, coordinates and GPU counters are three distinct observations.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import {decode} from './arc-args.mjs'

const keys=['ia','primitives','vs','gs','emitted','clip_in','clip_out','ps']
const key=(window,list,slot)=>[window,list,slot].join('/')
function put(map,k,r) {
  if(map.has(k)) throw Error('duplicate probe '+k)
  map.set(k,r)
}
export function rectStats(log) {
  const args=new Map(), probes=new Map(), queries=new Map(), grids=[]
  for(const line of log.split(/\r?\n/)) {
    if(line.includes('Arc args landed ')) {
      const r=decode(line.split('Arc args landed ')[1])
      if(r.kind===0 && r.rect==='GeometryShader' && r.words[0]===3 && r.instances>0)
        put(args,key(r.record,r.list,r.slot),r)
    } else if(line.includes('Arc rect counters ')) {
      const m=line.match(/Arc rect counters window=(\d+) list=(\d+) slot=(\d+) ia=(\d+) primitives=(\d+) vs=(\d+) gs=(\d+) emitted=(\d+) clip_in=(\d+) clip_out=(\d+) ps=(\d+)$/)
      if(!m || !m.slice(4).every(x=>Number.isSafeInteger(+x))) throw Error('invalid counters')
      put(queries,key(...m.slice(1,4)),Object.fromEntries(keys.map((k,j)=>[k,+m[4+j]])))
    } else if(line.includes('Arc tiles landed ')) {
      const m=line.match(/Arc tiles landed window=(\d+) list=(\d+) slot=(\d+) stage="([0-9a-f]+)" count=(\d+) verified=(true|false) /)
      if(!m) throw Error('invalid coordinates')
      put(probes,key(...m.slice(1,4)),{stage:m[4],count:+m[5],verified:m[6]==='true'})
    } else if(line.includes('Arc tile input grid ')) grids.push(line)
  }
  if(!args.size) throw Error('no active three-vertex GS arguments')
  for(const k of [...queries.keys(),...probes.keys()]) if(!args.has(k)) throw Error('unmatched probe '+k)
  const rows=[],unmeasured=[]
  for(const [k,a] of args) {
    const p=probes.get(k), q=queries.get(k)
    const n=a.instances, base={id:k,shader:a.stage,n}
    if(p && (p.stage!==a.stage || p.count!==n)) throw Error('coordinate mismatch '+k)
    if(!p?.verified || !q) {
      unmeasured.push({...base,verified:p?.verified??null,counters:!!q})
      continue
    }
    rows.push({...base,...q,iaMatches:q.ia===3*n&&q.primitives===n,gsMatches:q.gs===n&&q.emitted===2*n,psPerTile:q.ps/n})
  }
  const total=Object.fromEntries(['n',...keys].map(k=>[k,rows.reduce((s,r)=>s+r[k],0)]))
  return {logSHA256:createHash('sha256').update(log).digest('hex'),
    argumentInstances:total.n+unmeasured.reduce((s,r)=>s+r.n,0),total,unmeasured,rows,grids,
    note:'Totais apenas dos pares verificados. Instâncias sem sonda não comprovam cobertura, omissão de blocos ou cor final. Grades de origens diferentes não são somadas.'}
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [file,out]=process.argv.slice(2)
  const report=rectStats(fs.readFileSync(file,'utf8'))
  if(out) fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n',{flag:'wx'})
  console.log(report.argumentInstances,report.total,report.unmeasured)
}
