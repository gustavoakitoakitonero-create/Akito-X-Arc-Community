// SPDX-License-Identifier: GPL-3.0-or-later
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'

const round=n=>Number.isFinite(n)?+n.toFixed(5):null
const total=(rows,k)=>rows.reduce((s,r)=>s+r[k],0)
const check=(v,m)=>{if(!v)throw Error(m)}
const heapFields='frame sends small large copies take_ns plan_ns pack_ns send_ns eligible overlap reference_ns different verified sweep_ns'.split(' ')
const displayFields='frame present interval last_hr stats_hr last shown refresh sync qpc cost_ns'.split(' ')
function decode(line,fields) {
  const values=Object.fromEntries([...line.matchAll(/\b([a-z_]+)=(-?\d+)(?=\s|$)/g)].map(m=>[m[1],Number(m[2])]))
  const t=Date.parse(line.split(' ')[0])
  check(Number.isFinite(t)&&fields.every(k=>Number.isSafeInteger(values[k])&&
    (values[k]>=0||['present','stats_hr','last_hr'].includes(k))),'invalid counter sample')
  return {...values,t}
}
function readDisplay(all,from,to) {
  const samples=all.filter(r=>r.t>=from&&r.t<to)
  check(samples.length>1&&all[0].t<=from&&all.at(-1).t>=to,'incomplete display window')
  const valid=r=>!r.stats_hr&&!r.last_hr&&!r.present&&r.interval===1
  const failures=samples.filter(r=>!valid(r))
  let observations=0,skipped=0,repeats=0,broken=0,frameGaps=0,lastGaps=0
  const refreshSteps={}
  for(let i=1;i<samples.length;i++){
    const a=samples[i-1],b=samples[i]
    check(b.t>=a.t,'clock moved backwards')
    if(b.frame!==a.frame+1)frameGaps++
    if(!valid(a)||!valid(b))continue
    if(b.last!==a.last+1)lastGaps++
    const step=b.shown-a.shown,refresh=b.refresh-a.refresh
    if(step<0||refresh<0||b.qpc<a.qpc||b.sync<a.sync||(step>0&&refresh===0)){
      broken++
      continue
    }
    if(step===0){repeats++;continue}
    observations++
    skipped+=step-1
    if(step===1)refreshSteps[refresh]=(refreshSteps[refresh]??0)+1
  }
  const a=samples[0],b=samples.at(-1),span=(b.t-a.t)/1000
  const stable=span>0&&!failures.length&&!broken&&!frameGaps&&!lastGaps&&b.refresh>a.refresh&&b.shown>a.shown
  return {span:round(span),queries:samples.length,validSequence:stable,
    failed:failures.length,firstFailure:failures[0]??null,broken,frameGaps,lastGaps,
    observations,repeats,unobservedIds:skipped,refreshSteps,
    presentCallsPerSecond:!lastGaps&&!failures.length?round((b.last-a.last)/span):null,
    observedAdvancesPerSecond:stable?round(observations/span):null,
    dxgiCountRate:stable?round((b.shown-a.shown)/span):null,
    refreshCountRate:stable?round((b.refresh-a.refresh)/span):null,
    meanQueryUs:round(total(samples,'cost_ns')/samples.length/1000),
    maxQueryUs:Math.max(...samples.map(r=>r.cost_ns))/1000,
    note:'Counts from DXGI. Repeated polls and unseen IDs do not prove duplicated or dropped content. No scanout latency or distinct image claim.'}
}
function readHeap(all,from,to){
  const blocks=all.filter(r=>r.t>=from&&r.t<to)
  check(blocks.length>=2,'incomplete heap window')
  const mode=blocks[0].mode
  for(const [i,b] of all.entries()){
    check(b.mode===mode&&b.frame===30*(i+1),'missing block or mode change')
    check(b.eligible<=b.sends&&b.verified===(mode==='Verify'?b.eligible:0)&&b.different<=b.verified,'invalid comparison')
  }
  // Drop the block spanning the start boundary. The last incomplete
  // 30-frame block is deliberately not extrapolated.
  const rows=blocks.slice(1),frames=rows.length*30
  const totals=Object.fromEntries(heapFields.slice(1).map(k=>[k,total(rows,k)]))
  const msPerInterval=Object.fromEntries(['take','plan','pack','send','reference','sweep'].map(k=>[k,round(totals[k+'_ns']/frames/1e6)]))
  return {mode,frames,seconds:round((blocks.at(-1).t-blocks[0].t)/1000),totals,msPerInterval,
    allVerified:total(all,'verified'),allDifferent:total(all,'different'),
    note:'Paired timings include canonical sorting on eligible batches. Unpaired plan timing excludes downstream sorting. CPU wall times can overlap GPU work.'}
}
function writerDeltas(rows,heap,from,to){
  if(!rows.length)return null
  check(rows.length===heap.length&&rows.every((r,i)=>r.frame===heap[i].frame&&
    (!i||['parks','success','busy_after'].every(k=>r[k]>=rows[i-1][k]))),'incomplete writer counters')
  const selected=rows.filter((_,i)=>heap[i].t>=from&&heap[i].t<to)
  const delta=k=>selected.at(-1)[k]-selected[0][k]
  const parks=delta('parks')
  return {parks,returnedTrue:delta('success'),stillBusy:delta('busy_after'),
    note:'Sampled cumulative counters. A successful return may be an early wake. Only the subsequent full Acquire scan authorizes submission.'}
}
export function analyze(log,p){
  check(p.reachedEnd&&p.seconds>0&&p.overall.mean.dlssfg_ms===0&&createHash('sha256').update(log).digest('hex')===p.logSHA256,'producer or source')
  const from=Date.parse(p.anchorUTC),to=from+p.seconds*1000,heap=[],display=[],writers=[]
  for(const line of log.split('\n')){
    if(line.includes('Arc writers v1 '))writers.push(decode(line,['frame','parks','success','busy_after']))
    if(line.includes('Arc display v1 '))display.push(decode(line,displayFields))
    if(line.includes('Arc heap v1 ')){
      const mode=line.match(/\bmode=(Control|Verify|Sweep)\b/)?.[1]
      check(mode,'heap mode')
      heap.push({...decode(line,heapFields),mode})
    }
  }
  return {anchor:p.anchorUTC,logSHA256:p.logSHA256,producerIntervals:p.overall.samples,display:readDisplay(display,from,to),
    heap:readHeap(heap,from,to),writers:writerDeltas(writers,heap,from,to)}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [source,producer,out]=process.argv.slice(2)
  const report=analyze(fs.readFileSync(source,'utf8'),JSON.parse(fs.readFileSync(producer,'utf8')))
  fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n',{flag:'wx'})
  console.log(JSON.stringify(report))
}
