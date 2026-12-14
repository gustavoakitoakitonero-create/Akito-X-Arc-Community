// SPDX-License-Identifier: GPL-3.0-or-later
// Matched GPU timestamps only. Exclude debug samples and the first round.
import fs from "node:fs"
import {createHash} from "node:crypto"
const reports=[]
for(const path of process.argv.slice(2)){
  const log=fs.readFileSync(path,'utf8')
  const head=log.match(/^agility=(True|False) indexed=True transition=True\r?\n/)
  if(!head || /FAIL|DX ERROR/.test(log)) throw Error('invalid transition run')
  const rows=log.split(/\r?\n/).filter(l=>l.includes('verified=62')).map(l=>Object.fromEntries([...l.matchAll(/(\w+)=([\d.]+)/g)].map(m=>[m[1],Number(m[2])])))
  const report={path,sha256:createHash('sha256').update(log).digest('hex'),debug:rows.filter(x=>x.debug).length,total:rows.length}
  if(report.debug!==(head[1]==='True'?0:72)) throw Error('unexpected debug series')
  const valid=rows.filter(r=>!r.debug)
  if(valid.length!==720||valid.some((r,i)=>r.fence!==i+1 || !(r.gpu_us>0)
      || r.round!==Math.floor(i/72) || r.mode!==((i%3+r.round)%3)
      || ![12,32].includes(r.pitch) || ![r.placed,r.direct,r.rebind,r.count].every(x=>[0,1].includes(x))
      || (r.direct&&r.count)))throw Error('series')
  const groups=new Map()
  for(const row of valid.filter(x=>x.round>=1)){
   const key=[row.round,row.direct,row.placed,row.pitch,row.rebind,row.count].join(':')
   if(!groups.has(key))groups.set(key,[])
   const a=groups.get(key)
   if(a[row.mode])throw Error('duplicate')
   a[row.mode]=row
  }
  if(groups.size!==216)throw Error('missing')
  for(const [name,select] of Object.entries({all:r=>true,direct:r=>r.direct,indirect:r=>!r.direct,like12:r=>!r.direct&&r.pitch===32&&!r.rebind&&!r.count})){
   const g=Array.from(groups.values()).filter(a=>select(a[0]))
   const q=(s,p)=>s.toSorted((x,y)=>x-y)[Math.ceil(s.length*p)-1]
   const values=[0,1,2].map(mode=>{
    const t=g.map(a=>a[mode].gpu_us)
    const d=g.map(a=>a[mode].gpu_us-a[0].gpu_us)
    return {mode,n:t.length,p50:q(t,0.5),p95:q(t,0.95),medianExtraUsPerPair:q(d,0.5)/62,pairedPct:q(g.map((a,i)=>d[i]*100/a[0].gpu_us),0.5)}
   })
   report[name]=values
  }
  reports.push(report)

}
if (!reports.length) throw Error('Pass the indexed transition logs to analyse')
console.log(JSON.stringify(reports,null,2))
