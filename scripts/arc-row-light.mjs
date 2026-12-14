// SPDX-License-Identifier: GPL-3.0-or-later
// Relative SDR code values before overlays. Never identify a bug from a flash alone.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import {flashes} from './arc-blinks.mjs'
const check=(ok,why)=>{if(!ok)throw Error(why)}
const integer=s=>{check(/^\d+$/.test(s)&&Number.isSafeInteger(+s),'invalid integer');return +s}
export const header='frame,title_present,width,height,format,'+
  Array.from({length:72},(_,i)=>'r'+Math.floor(i/24)+'c'+i%24).join(',')
function longest(row,dir){
  let n=0,best=0
  for(const d of row){n=d===dir?n+1:0;best=Math.max(best,n)}
  return best
}
export function bands(csv,light){
  const base=flashes(light)
  const sparse=light.trimEnd().split(/\r?\n/).slice(1)
  const lines=csv.trimEnd().split(/\r?\n/)
  check(lines.shift()===header&&lines.length===base.frames,'mismatched band capture')
  const data=lines.map((line,i)=>{
    const a=line.split(','),s=sparse[i].split(',')
    check(a.length===77&&a[0]===s[0]&&a[1]===s[1],'sample identity')
    const title=integer(a[1])
    if(a.slice(2).every(v=>v===''))return {title}
    check(a.slice(2,5).join()===s.slice(2,5).join()&&integer(a[2])<=4096,'layout')
    const y=a.slice(5).map(integer)
    check(y.every(v=>v<=25500),'out of range')
    return {title,layout:a.slice(2,5).join(),y}
  })
  const candidates=[],local=new Set(base.events.map(e=>e.title))
  let compared=0,any=0
  for(let i=1;i<data.length-1;i++){
    const a=data[i-1],b=data[i],c=data[i+1]
    if(!b.y||a.layout!==b.layout||b.layout!==c.layout||a.title+1!==b.title||b.title+1!==c.title)continue
    compared++
    const signal=b.y.map((v,k)=>{
      const p=a.y[k],q=c.y[k]
      if(Math.abs(p-q)>800)return 0
      return v>=Math.max(p,q)+2800?1:v<=Math.min(p,q)-2800?-1:0
    })
    if(signal.some(Boolean))any++
    for(const dir of [1,-1]){
      const rows=[0,24,48].map(s=>signal.slice(s,s+24))
      const counts=rows.map(r=>r.filter(v=>v===dir).length)
      const spans=rows.map(r=>longest(r,dir))
      // At least 1/3 of one row in a contiguous run, or 1/4 of two rows each.
      if(Math.max(...spans)<8&&counts.filter(n=>n>=6).length<2)continue
      candidates.push({index:i+1,title:b.title,dir,counts,spans,legacyHit:local.has(b.title),
        masks:rows.map(r=>r.map(v=>v===dir?'#':'.').join('')),
        before:a.y,at:b.y,after:c.y})
    }
  }
  check(compared>0,'no comparable rows')
  return {sha256:createHash('sha256').update(csv).digest('hex'),legacy:base.sha256,frames:data.length,
    compared,any,candidates,uniqueTitles:new Set(candidates.map(c=>c.title)).size}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [stem,out]=process.argv.slice(2)
  const r=bands(fs.readFileSync(stem+'.bands.csv','utf8'),fs.readFileSync(stem+'.light.csv','utf8'))
  fs.writeFileSync(out,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log({...r,candidates:r.candidates.slice(0,5).map(({title,dir,masks})=>({title,dir,masks}))})
}
