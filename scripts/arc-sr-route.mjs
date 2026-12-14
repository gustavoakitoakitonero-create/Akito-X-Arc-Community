// SPDX-License-Identifier: GPL-3.0-or-later
// A reviewer chooses a capture at the same scene landmark on each pass.
// Use the 20 s before it, 20 s after it and the full 120 s observation.
// Neither the capture time nor a matching route establishes camera equality.
import fs from 'node:fs'
import {join} from 'node:path'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import {loadBands} from './arc-load.mjs'
import {displayWindow} from './arc-display.mjs'

const digest=data=>createHash('sha256').update(data).digest('hex')
const check=(v,reason)=>{if(!v) throw Error(reason)}
const one=(values,what)=>{
  const unique=[...new Set(values)]
  check(unique.length===1,'missing or conflicting '+what)
  return unique[0]
}
export function srContext(log){
  const build=one([...log.matchAll(/Akito X Arc build build="([^"]+)"/g)].map(m=>m[1]),'build')
  const matches=log.split(/\r?\n/).filter(l=>l.includes("the title's upscaler context made"))
  const context=one(matches.map(line=>{
    const m=line.match(/(XeSS|FSR): the title's upscaler context made flags=(\S+) max_render=(\d+x\d+) (?:output|max_upscale)=(\d+x\d+) /)
    check(m,'unexpected context')
    const detail=m[1]==='XeSS'?line.match(/preset="([^"]+)".*0, success/):line.match(/runs="([^"]+)"/)
    check(detail,'missing preset or runtime')
    return JSON.stringify({api:m[1],flags:m[2],render:m[3],output:m[4],detail:detail[1]})
  }),'SR context')
  const active=one([...log.matchAll(/upscaler: the title made its FidelityFX context upscaler="([^"]+)"/g)].map(m=>m[1]),'selected SR')
  const info=JSON.parse(context)
  check(info.api===active,'selected SR mismatch')
  check(!/ERROR larp_gpu::(?:fsr|xess|dlss):|(?:FSR|XeSS): (?:a call failed|a dispatch|the title's upscaler context was not made)/.test(log),'SR error in trace')
  if(active==='XeSS')check(/XeSS: context initialised .*result=0, success/.test(log),'missing XeSS init')
  return {build,...info}
}
export function passage(dir,displayCsv,frame){
  check(Number.isSafeInteger(frame)&&frame>0,'invalid capture number')
  const anchor=join(dir,'captures','frame-'+frame+'.png')
  const at=Math.ceil(fs.statSync(anchor).mtimeMs/1000)*1000
  const log=fs.readFileSync(join(dir,'core.log'),'utf8')
  const title=fs.readFileSync(join(dir,'title.log'),'utf8')
  check(title.includes('Arc DX12: only rendered frames enabled')&&title.includes('frame generation versions none'),'missing rendered-only evidence')
  const sr=srContext(log)
  const csv=fs.readFileSync(displayCsv,'utf8')
  const pid=Number(csv.match(/^# pid,(\d+)/)?.[1])
  const data=join(dir,'data')
  const signal=fs.readdirSync(data).filter(f=>/^arc-removal-.*\.log$/.test(f))
  check(signal.length===1,'removal monitor')
  const monitor=fs.readFileSync(join(data,signal[0]),'utf8')
  check(monitor.startsWith('armed pid='+pid+' ')&&!monitor.includes('end unix_ms='),'wrong PID or removal')
  const range=(offset,seconds)=>{
    const start=new Date(at+offset*1000).toISOString()
    const host=loadBands(log,seconds,start)
    const display=displayWindow(csv,pid,start,seconds)
    check(host.reachedEnd&&display.gpuBusyMs?.n===display.presents,'incomplete measurement')
    return {start,seconds,display,hostSamples:host.overall.samples,zeroDraws:host.budget.zeroDraws,means:host.overall.mean,
      late:host.budget.overBudget30}
  }
  return {sr,pid,frame,captureSHA256:digest(fs.readFileSync(anchor)),logSHA256:digest(log),titleSHA256:digest(title),
    routeSHA256:digest(fs.readFileSync(join(dir,'route.txt'))),
    before:range(-20,20),after:range(0,20),whole:range(-20,120)}
}
export function compare(a,b){
  check(a.pid!==b.pid&&a.logSHA256!==b.logSHA256,'same run')
  check(a.routeSHA256===b.routeSHA256,'route mismatch')
  for(const key of ['build','flags','render','output'])check(a.sr[key]===b.sr[key],'mismatch '+key)
  check(a.sr.api!==b.sr.api,'same upscaler')
  return {a,b,note:'Scene anchor verified separately. Equal context limits and script do not guarantee equal motion, workload, unique frames or scanout.'}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [d1,c1,f1,d2,c2,f2,out]=process.argv.slice(2)
  const result=compare(passage(d1,c1,+f1),passage(d2,c2,+f2))
  fs.writeFileSync(out,JSON.stringify(result,null,2)+'\n',{flag:'wx'})
  for(const p of [result.a,result.b])for(const key of ['before','after','whole']){
    const {display:d,means:m}=p[key]
    console.log(p.sr.api,key,d.displayedRate,d.low1,d.displayMs.p99,d.gpuBusyMs.mean,m.draws,m.gpu_wait_ms,m.thin_wait_ms)
  }
}
