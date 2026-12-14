// SPDX-License-Identifier: GPL-3.0-or-later
// Compare load pressure at the worst measured headroom. Subtract the
// process's starting private bytes from the baseline, not from the peak.
// System growth includes concurrent applications and OS allocations.
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import {memorySamples} from './arc-commit.mjs'
const GiB=2**30,MiB=2**20
const mb=n=>Math.round(n/MiB*100)/100
export function pressureProfile(rows){
  if(!rows.length)throw Error('No samples')
  const first=rows[0]
  const initial=first.used-first.private
  if(initial<0)throw Error('Impossible private bytes')
  const peak=rows.reduce((a,b)=>a.free<=b.free?a:b)
  const high=rows.reduce((a,b)=>a.used>=b.used?a:b)
  const at=r=>r.start-first.start
  const gap=rows.slice(1).reduce((v,r,i)=>Math.max(v,r.start-rows[i].end),0)
  const nearest=ms=>rows.findLast(r=>r.end<=peak.start-ms)
  const start=rows.find(r=>r.free<8*GiB)
  const lowest=ms=>rows.filter(r=>at(r)<ms).reduce((a,b)=>a.free<=b.free?a:b)
  return {
    samples:rows.length,spanMs:at(rows.at(-1)),worstGapMs:gap,peakMs:at(peak),
    firstBelow8Ms:start?at(start):null,marginAtPeakMiB:mb(peak.free),privateAtPeakMiB:mb(peak.private),
    estimatedGrowthAtPeakMiB:mb(peak.used-initial),otherGrowthMiB:mb(peak.used-initial-peak.private),
    limitDeltaMiB:mb(peak.limit-first.limit),maxObservedGrowthMiB:mb(high.used-initial),
    minimumIn120MiB:mb(lowest(120000).free),covers120:at(rows.at(-1))>=120000,
    leading:[500,1000,5000,10000].map(ms=>{
      const r=nearest(ms)
      return !r||peak.start-r.end>ms+300?null:{ms:peak.start-r.end,
        usedDeltaMiB:mb(peak.used-r.used),privateDeltaMiB:mb(peak.private-r.private)}
    })
  }
}

function inspect(folder,metaFile){
  const read=f=>fs.readFileSync(f,'utf8')
  const meta=JSON.parse(read(metaFile)), pid=meta.pid
  if(meta.series!=='commit')throw Error('Requires 10 Hz commit series')
  const rows=memorySamples(read(metaFile.replace(/\.json$/,'.csv')),meta)
  const t0=rows[0].start
  const log=read(path.join(folder,'core.log'))
  if(!(Math.abs(t0-Date.parse(log.split(' ',1)[0]))<3000)) throw Error('Session time mismatch')
  const armed=fs.readdirSync(path.join(folder,'data')).filter(n=>n.startsWith('arc-removal-'+pid+'-'))
  if(armed.length!==1)throw Error('PID mismatch')
  const fault=log.match(/^(\S+Z).*?(?:system headroom after device removal|device removed at fence sentinel|0x887A000[56])/m)
  const end=fault?Date.parse(fault[1]):Infinity
  const seen=rows.filter(r=>r.end<end)
  const result=pressureProfile(seen)
  const peak=t0+result.peakMs
  const samples=[...log.matchAll(/^(\S+Z).*?hostmem: .*?in the PC's memory (\d+): .*?free in the layer's heaps there (\d+);/gm)]
    .map(m=>({fromPeakMs:Date.parse(m[1])-peak,totalMiB:+m[2],freeInsideMiB:+m[3]}))
  return {session:path.basename(folder),pid,hash:meta.exe_sha256,seriesHash:meta.csv_sha256,
    logHash:createHash('sha256').update(log).digest('hex'),removed:fault?.[1]??null,
    ...result,priorHeapSample:samples.findLast(x=>x.fromPeakMs<=0)??null}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [out,...items]=process.argv.slice(2)
  if(!items.length||items.length%2)throw Error('output.json [story-dir commit.json] ...')
  const results=[]
  for(let i=0;i<items.length;i+=2)results.push(inspect(items[i],items[i+1]))
  fs.writeFileSync(out,JSON.stringify(results,null,2)+'\n',{flag:'wx'})
  for(const r of results)console.log(r.session,r.peakMs,r.firstBelow8Ms,r.marginAtPeakMiB,
    r.maxObservedGrowthMiB,r.otherGrowthMiB,r.leading[1]?.privateDeltaMiB,r.priorHeapSample?.freeInsideMiB,r.removed)
}
