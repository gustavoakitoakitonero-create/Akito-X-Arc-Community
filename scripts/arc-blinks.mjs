// SPDX-License-Identifier: GPL-3.0-or-later
// Sparse pre-overlay measurements, not a luminance or a scanout meter.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
const header='frame,title_present,width,height,format,tl,tr,center,bl,br'
const check=(v,s)=>{if(!v)throw Error(s)}
const u=v=>{check(/^\d+$/.test(v)&&Number.isSafeInteger(+v),'invalid sample');return Number(v)}

export function flashes(csv) {
  const lines=csv.trimEnd().split(/\r?\n/)
  check(lines.shift()===header&&lines.length>2,'invalid light log')
  const rows=lines.map((line,i)=>{
    const f=line.split(',')
    check(f.length===10&&u(f[0])===i+1,'misaligned sample')
    const title=u(f[1])
    if(f.slice(2).every(v=>!v))return {title}
    const [width,height,format,...l]=f.slice(2).map(u)
    check(width>=32&&height>=5&&[27,28,29,87,90,91].includes(format)&&l.every(x=>x<=25500),'unsupported light values')
    return {title,layout:[width,height,format].join('/'),l}
  })
  let comparable=0
  const events=[]
  for(let i=1;i+1<rows.length;i++) {
    const a=rows[i-1],b=rows[i],c=rows[i+1]
    if(!b.l||a.layout!==b.layout||b.layout!==c.layout||a.title+1!==b.title||b.title+1!==c.title)continue
    comparable++
    // 28/255 code-value jump from both neighbours, which agree within 8/255.
    // Require common direction across the plane for a widespread candidate.
    const change=b.l.map((x,j)=>{
      const p=a.l[j],q=c.l[j]
      if(Math.abs(p-q)>800)return 0
      if(x>=Math.max(p,q)+2800)return 1
      if(x<=Math.min(p,q)-2800)return -1
      return 0
    })
    const rising=change.filter(v=>v===1).length,falling=change.filter(v=>v===-1).length
    if(rising+falling) events.push({frame:i+1,title:b.title,rising,falling,change,
      widespread:Math.max(rising,falling)>=3,nearBlack:b.l.every(v=>v<=400),before:a.l,at:b.l,after:c.l})
  }
  return {sha256:createHash('sha256').update(csv).digest('hex'),frames:rows.length,
    readable:rows.filter(r=>r.l).length,comparable,skipped:rows.length-2-comparable,
    widespread:events.filter(e=>e.widespread).length,events}
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [file,out]=process.argv.slice(2)
  const report=flashes(fs.readFileSync(file,'utf8'))
  check(report.comparable>0,'no comparable triples')
  fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n',{flag:'wx'})
  console.log({...report,events:report.events.length})
}
