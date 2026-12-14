// SPDX-License-Identifier: GPL-3.0-or-later
// A changed texel is positive evidence. An unchanged value could be
// a store of the same value. Totals across draws need not be unique pixels.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {rectStats} from './arc-rect-stats.mjs'
const key=m=>m.slice(1,4).join('/')
function four(s,edge=false) {
  const a=JSON.parse(s)
  if(a.length!==4||a.some(v=>!Number.isSafeInteger(v)||v<0||v>512))throw Error('invalid band')
  if(edge&&(a[2]+a[3]>64||a[2]>a[0]||a[3]>a[1]))throw Error('invalid edge')
  return a
}
function hdr(text,invalid,format) {
  if(format!==10) {
    if(text!=='None'||invalid.some(Boolean))throw Error('non-FP16 input')
    return null
  }
  if(!/^Some\(\[.*\]\)$/.test(text))throw Error('missing FP16 data')
  const rgb=JSON.parse(text.slice(5,-1).replace(/Some\((\[[\d.eE+, -]+\])\)/g,'$1').replace(/\bNone\b/g,'null'))
  if(rgb.length!==4||rgb.some((v,i)=>invalid[i]===512?v!==null:
    !Array.isArray(v)||v.length!==3||v.some(n=>!Number.isFinite(n)||n<0||n>131008)))throw Error('invalid FP16 data')
  return rgb
}
function rawSums(s,format,changed){
  if(s===undefined)return null // legacy log
  if(format!==27&&format!==28){
    if(s!=='None')throw Error('unexpected raw data')
    return null
  }
  if(!/^Some\(\[.*\]\)$/.test(s))throw Error('missing raw data')
  const raw=JSON.parse(s.slice(5,-1))
  if(raw.length!==4||raw.some((a,j)=>!Array.isArray(a)||a.length!==12||
    a.some(v=>!Number.isSafeInteger(v)||v<0||v>512*255)||
    a.slice(8).some((v,i)=>v<Math.abs(a[i]-a[i+4])||v>changed[j]*255)||
    a.slice(8).reduce((x,y)=>x+y,0)<changed[j]))throw Error('inconsistent raw data')
  return raw
}
export function tileViews(text){
  const rect=rectStats(text), views=new Map(), owners=new Map(), warnings=[]
  const args=new Map([...rect.rows,...rect.unmeasured].map(x=>[x.id,x]))
  for(const line of text.split(/\r?\n/)){
    if(/Arc (tile UAV map failed|args list limit|args slot limit|tiles probe limit|light strips (limit|unsupported|skipped))/.test(line)){
      warnings.push(line)
      continue
    }
    if(line.includes('Arc tile views ')){
      const m=line.match(/Arc tile views window=(\d+) list=(\d+) slot=(\d+) instances=(\d+) bound=(\d+) sampled=(\d+) overflow=(true|false)$/)
      if(!m||!args.has(key(m))||views.has(key(m)))throw Error('unmatched or duplicate view')
      const id=key(m),a=args.get(id),bound=+m[5],sampled=+m[6]
      if(a.n!==+m[4]||bound>12||sampled>bound)throw Error('inconsistent view')
      views.set(id,{id,instances:a.n,shader:a.shader,ps:a.ps??null,bound,sampled,overflow:m[7]==='true',bands:[]})
    } else if(line.includes('Arc tile UAV ')){
      const m=line.match(/Arc tile UAV window=(\d+) list=(\d+) slot=(\d+) owner=([1-9]\d*) format=(\d+) width=(\d+) height=(\d+) upper=(\[[\d, ]+\]) lower=(\[[\d, ]+\]) invalid=(\[[\d, ]+\]) rgb=(.*)$/)
      if(!m||!views.has(key(m)))throw Error('unmatched UAV')
      const row=views.get(key(m)), owner=m[4], format=+m[5], extent=m[6]+'x'+m[7]
      if(!['960x544','768x432'].includes(extent)||row.bands.some(b=>b.owner===owner))throw Error('invalid or duplicate owner')
      const parts=m[11].split(' raw=')
      if(parts.length>2)throw Error('duplicate raw data')
      const upper=four(m[8],true),lower=four(m[9],true),invalid=four(m[10]),rgb=hdr(parts[0],invalid,format)
      const changed=[...upper.slice(0,2),...lower.slice(0,2)]
      const raw=rawSums(parts[1],format,changed)
      if(!owners.has(owner))owners.set(owner,{owner,format,extent,draws:0,changedDraws:0,changes:[0,0,0,0],invalid:0})
      const summary=owners.get(owner)
      if(summary.extent!==extent||summary.format!==format)throw Error('owner identity mismatch')
      summary.draws++
      if(changed.some(Boolean))summary.changedDraws++
      changed.forEach((x,i)=>summary.changes[i]+=x)
      summary.invalid+=invalid.reduce((s,x)=>s+x,0)
      row.bands.push({owner,format,extent,upper,lower,invalid,rgb,raw})
    }
  }
  if(!views.size)throw Error('no tile UAV bind observations')
  const rows=Array.from(views.values())
  const partial=rows.filter(r=>r.overflow||r.sampled!==r.bound||r.bands.length!==r.sampled||!r.bound||!r.ps).map(r=>r.id)
  if(rows.some(r=>r.bands.length>r.sampled))throw Error('unexpected UAV count')
  const missing=Array.from(args.keys()).filter(k=>!views.has(k))
  return {sha256:rect.logSHA256,owners:Array.from(owners.values()),warnings,missing,partial,rows}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [file,out]=process.argv.slice(2)
  const report=tileViews(fs.readFileSync(file,'utf8'))
  fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n',{flag:'wx'})
  console.log({rows:report.rows.length,missing:report.missing.length,partial:report.partial.length,warnings:report.warnings.slice(0,4)})
  console.log(report.owners)
}
