// SPDX-License-Identifier: GPL-3.0-or-later
// Fixed time bins. Host and display records are joined by window, not by
// individual frames, since presentation and the host scopes overlap.
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'
import {displayWindow} from './arc-display.mjs'
import {loadBands} from './arc-load.mjs'

export function segments(csv,log,pid,report){
  const start=Date.parse(report.anchorUTC)
  if(!Number.isFinite(start)||report.seconds!==120||!report.reachedEnd)throw Error('invalid reference')
  const whole=displayWindow(csv,pid,report.anchorUTC,120)
  const bins=[]
  for(let second=0;second<120;second+=10){
    const t=new Date(start+second*1000).toISOString()
    const d=displayWindow(csv,pid,t,10)
    const p=loadBands(log,10,t)
    if(report.logSHA256!==p.logSHA256)throw Error('wrong producer log')
    const m=p.overall.mean
    bins.push({second,visible:d.visible,fps:d.displayedRate,presents:d.presents,dropped:d.dropped,
      samples:p.overall.samples,zero:p.budget.zeroDraws,draws:m.draws,gpuBusy:d.gpuBusyMs?.mean,
      classified:d.visible-d.unclassified,busyCount:d.gpuBusyMs?.n,p95:d.displayMs.p95,p99:d.displayMs.p99,
      prep:m.prep_ms,gpuWait:m.gpu_wait_ms,thin:m.thin_wait_ms,pso:m.pso_wait_ms})
  }
  const sum=k=>bins.reduce((n,row)=>n+row[k],0)
  if(sum('samples')!==report.overall.samples || ['presents','dropped','visible'].some(k=>sum(k)!==whole[k]))
    throw Error('inconsistent boundaries')
  return {pid,anchorUTC:report.anchorUTC,displayHash:whole.sha256,logHash:report.logSHA256,bins}
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [csv,log,pid,report,out]=process.argv.slice(2)
  const read=f=>fs.readFileSync(f,'utf8')
  const r=segments(read(csv),read(log),+pid,JSON.parse(read(report)))
  fs.writeFileSync(out,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  for(const row of r.bins) console.log(row.second,row.fps,row.gpuBusy,row.draws,row.prep,row.gpuWait,row.thin,row.pso,row.p99)
}
