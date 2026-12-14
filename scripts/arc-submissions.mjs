// SPDX-License-Identifier: GPL-3.0-or-later
// Queue submission windows use the next present number. Never assume a
// particular screen write, fence completion or argument value from a marker.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'

const prefix='Arc grid submit '
const header=/^window=(\d+) submission=(\d+) queue=(graphics|compute) end_fence=(\d+) queued=(true|false) slot=(\d+) list=(\d+) marker=(\d+) (dispatch|indirect) \[compute ([\da-f]+)\] (.*)$/
const suffix=/^(.+) cs=([\da-f]+) guest_group=(unknown|\d+x\d+x\d+) replaced=(true|false) fallback=(true|false) stores_images=(true|false) counted_in_threads=(true|false)$/

export function gridRow(text) {
  const h=text.match(header)
  const m=h?.[11].match(suffix)
  if(!m || m[2]!==h[10]) throw Error('unmatched shader or malformed metadata')
  const row={window:Number(h[1]),submission:h[2],queue:h[3],endFence:h[4],queued:h[5]==='true',slot:Number(h[6]),
    list:h[7],marker:Number(h[8]),operation:h[9],shader:h[10],guestGroup:m[3],replaced:m[4]==='true',fallback:m[5]==='true',
    storesImages:m[6]==='true',countedInThreads:m[7]==='true'}
  if (row.operation==='indirect') {
    const a=m[1].match(/^kind=2 max=(\d+) stride=(\d+)$/)
    if(!a) throw Error('unexpected indirect shape')
    return {...row,maxRecords:Number(a[1]),stride:Number(a[2])}
  }
  const a=m[1].match(/^groups=(\d+x\d+x\d+)(?: base=(\d+))?$/)
  if(!a) throw Error('unexpected direct shape')
  const dims=a[1].split('x').map(Number)
  if(dims.some(n=>n>65535)) throw Error('invalid dispatch dimension')
  return {...row,groups:a[1],base:Number(a[2]??0),total:dims.reduce((a,b)=>a*b,1)}
}

export function gridReport(text) {
  const rows=[], windows=new Map(), seen=new Set()
  if(text.includes('Arc dispatch window truncated')) throw Error('truncated sample')
  for(const line of text.split(/\r?\n/)){
    const i=line.indexOf(prefix)
    if(i<0)continue
    const r=gridRow(line.slice(i+prefix.length))
    const id=[r.submission,r.slot,r.list,r.marker].join('/')
    if(seen.has(id)) throw Error('duplicate marker')
    seen.add(id)
    if(!windows.has(r.window)) windows.set(r.window,{direct:0,indirect:0})
    const entry=windows.get(r.window)
    if(r.operation==='dispatch')entry.direct++
    else entry.indirect++
    rows.push(r)
  }
  if(!rows.length) throw Error('no compute submissions')
  return {scope:'Submitted guest compute markers. No GPU execution, attribution or indirect dimensions implied.',
    windows:Object.fromEntries(windows),rows}
}

// With the bounded journal exhausted, keep only windows strictly before
// the last one. Submission logging is serialized. Reject any reordering.
export function gridPrefix(text) {
  const cut=text.indexOf('Arc dispatch window truncated')
  if(cut<0) return gridReport(text)
  if(text.indexOf(prefix,cut)!==-1) throw Error('markers after truncation')
  const sample=gridReport(text.slice(0,cut))
  if(sample.rows.some((r,i,rows)=>i && r.window<rows[i-1].window))throw Error('window order')
  const discarded=sample.rows.at(-1).window
  const rows=sample.rows.filter(r=>r.window<discarded)
  if(!rows.length)throw Error('no complete prefix')
  delete sample.windows[discarded]
  return {...sample,rows,truncated:true,discarded,discardedRows:sample.rows.length-rows.length}
}

// Only candidates consistently submitted on every common window. Product
// matches are leads, not evidence of a resource dependency or pixel coverage.
export function compareGrids(a,b) {
  const common=Object.keys(a.windows).filter(w=>Object.hasOwn(b.windows,w)).map(Number)
  if(common.length<2)throw Error('insufficient common windows')
  function candidates(r,total) {
    const map=new Map()
    for(const t of r.rows) {
      if(t.operation!=='dispatch'||t.total!==total||!common.includes(t.window)||t.base!==0)continue
      const key=[t.shader,t.guestGroup,t.replaced,t.fallback,t.storesImages].join('/')
      if(!map.has(key))map.set(key,{windows:new Set(),dims:new Set()})
      map.get(key).windows.add(t.window)
      map.get(key).dims.add(t.groups)
    }
    return new Map([...map].filter(([,s])=>s.windows.size===common.length))
  }
  function matching(x,y) {
    const first=candidates(a,x),second=candidates(b,y)
    return [...first].filter(([k])=>second.has(k)).map(([key,v])=>({
      key,first:[...v.dims],second:[...second.get(key).dims]
    }))
  }
  return {common,full:matching(700,510),quarterFloor:matching(175,127),quarterCeil:matching(175,128)}
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  const read=process.argv[4]==='--prefix'?gridPrefix:gridReport
  const report=read(fs.readFileSync(process.argv[2],'utf8'))
  if(report.truncated)console.log('Truncated. Discarding window',report.discarded,'and all later ones.')
  if(process.argv[3])fs.writeFileSync(process.argv[3],JSON.stringify(report,null,2),{flag:'wx'})
  console.log(JSON.stringify(report.windows))
}
