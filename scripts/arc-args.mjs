// SPDX-License-Identifier: GPL-3.0-or-later
// Recording window and queue window are independent clocks. Never impute
// missing arguments from marker counts, or assume any pixel was shaded.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {gridReport} from './arc-submissions.mjs'

const prefix='Arc args landed '
const linePattern=/^window=(\d+) list=(\d+) slot=(\d+) kind=([012]) rect=(GeometryShader|None|ExpandTriangles) stage=([0-9a-f]+|unknown) counted=(true|false) enabled=(true|false) words=(\d+),(\d+),(\d+) pipeline=(.+)$/

export function decode(s) {
  const m=s.match(linePattern)
  if(!m)throw Error('malformed fenced sample')
  const [,window,list,slot,k,rect,stage,c,e,a,b,d,pipeline]=m
  const words=[a,b,d].map(Number), enabled=e==='true', counted=c==='true', kind=Number(k)
  if(Number(slot)>=512 || Number(window)<1 || words.some(n=>n>0xffffffff) ||
     (!enabled && (!counted || words.some(Boolean))))throw Error('invalid args')
  const base={record:Number(window),list,slot:Number(slot),kind,rect,stage,counted,enabled,words,pipeline}
  if(kind===2) {
    if(words.some(n=>n>65535))throw Error('dispatch out of range')
    return {...base,groups:words[0]*words[1]*words[2]}
  }
  const per=rect==='ExpandTriangles'?6:rect==='GeometryShader'?3:null
  // Input primitives only. Ignore the third draw word for tile counts.
  return {...base,rectanglesPerInstance:per && words[0]%per===0?words[0]/per:null,instances:words[1]}
}

export function argsReport(text) {
  const rows=[], seen=new Set(), markers=new Map()
  const issues=text.split(/\r?\n/).filter(l=>l.includes('Arc args ')&&!l.includes(prefix))
  for(const line of text.split(/\r?\n/)){
    const i=line.indexOf(prefix)
    if(i<0)continue
    const row=decode(line.slice(i+prefix.length))
    const id=[row.record,row.list,row.slot].join('/')
    if(seen.has(id))throw Error('replay or duplicate, cannot infer one submission')
    seen.add(id)
    rows.push(row)
  }
  if(!rows.length)throw Error('no fenced sample')
  for(const m of gridReport(text).rows){
    if(m.operation!=='indirect')continue
    const key=m.list+'/'+m.shader
    const found=markers.get(key)??[]
    found.push(m)
    markers.set(key,found)
  }
  const compute=rows.filter(r=>r.kind===2), matches={}
  const occurrences=new Map()
  for(const r of compute){
    const key=r.list+'/'+r.stage
    occurrences.set(key,(occurrences.get(key)??0)+1)
  }
  for(const r of compute){
    const key=r.list+'/'+r.stage
    const candidates=markers.get(key)
    if(occurrences.get(key)===1 && candidates?.length===1 && candidates[0].maxRecords===1){
      const {window,submission,queue,marker,guestGroup}=candidates[0]
      r.uniqueMarker={window,submission,queue,marker,guestGroup}
      matches[window]=(matches[window]??0)+1
    }
  }
  return {issues,records:rows.length,compute:compute.length,draw:rows.length-compute.length,
    countSuppressed:rows.filter(r=>!r.enabled).length,uniqueMatchesBySubmissionWindow:matches,rows}
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  const report=argsReport(fs.readFileSync(process.argv[2],'utf8'))
  const {rows,...summary}=report
  if(process.argv[3])fs.writeFileSync(process.argv[3],JSON.stringify(report,null,2),{flag:'wx'})
  console.log(JSON.stringify(summary))
}
