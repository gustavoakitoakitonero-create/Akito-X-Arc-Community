// SPDX-License-Identifier: GPL-3.0-or-later
// The watcher timestamp is the cut. It is NOT the time of the failing GPU instruction.
import fs from 'node:fs'
import path from 'node:path'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import {collectIncidents} from './arc-dred.mjs'
import {memorySamples} from './arc-commit.mjs'
function check(ok,msg){if(!ok)throw Error(msg)}
const sha=x=>createHash('sha256').update(x).digest('hex').toUpperCase()
const round=x=>+x.toFixed(3)
const max=a=>a.length?Math.max(...a):null
const percentile=(a,p)=>a.length?[...a].sort((a,b)=>a-b)[Math.ceil(a.length*p)-1]:null
export function preWindow(samples,end,seconds){
  const lo=end-seconds*1000
  return samples.filter(r=>r.start>=lo&&r.end<end)
}
function incident(story,reports){
  const dir=path.join(story,'data')
  const files=fs.readdirSync(dir).filter(n=>/^arc-removal-\d+-\d+\.log$/.test(n))
  check(files.length===1,'Watcher ambíguo')
  const text=fs.readFileSync(path.join(dir,files[0]),'utf8')
  const head=text.match(/^armed pid=(\d+) unix_ms=(\d+) dred=(true|false)/)
  const fail=text.match(/^removed unix_ms=(\d+) frame=(\d+) fence=\d+ reason=(0x[\da-f]+)/im)
  check(head&&fail&&+fail[1]>=+head[2]&&files[0].split('-')[2]===head[1],'Sem remoção válida')
  const end=+fail[1],pid=+head[1]
  const log=fs.readFileSync(path.join(story,'core.log'),'utf8')
  const incidents=collectIncidents(log).filter(r=>Math.abs(Date.parse(r.firstRemoved?.utc??r.at)-end)<2000)
  check(incidents.length<=1,'Mais de uma remoção')
  const r=incidents[0]
  const filesCsv=fs.readdirSync(reports).filter(n=>n.startsWith('arc-Commit-')&&n.endsWith('-'+pid+'.csv'))
  let mem=null,meta
  for(const f of filesCsv){
    const csv=fs.readFileSync(path.join(reports,f))
    const m=JSON.parse(fs.readFileSync(path.join(reports,f.replace('.csv','.json')),'utf8'))
    check(sha(csv)===m.csv_sha256&&m.pid===pid,'Série não íntegra')
    const t=memorySamples(csv.toString(),m)
    if(t[0].start<=end&&t.at(-1).end>=end-250){
      check(!mem,'Mais de uma fonte')
      mem=t;meta=m
    }
  }
  check(mem,'Falta telemetria do mesmo PID e período')
  const hitches=[]
  for(const line of log.split('\n')){
    if(!line.includes('hitch: frame interval exceeded threshold'))continue
    const t=Date.parse(line.split(' ')[0])
    if(!Number.isFinite(t)||t>=end||t<end-30000)continue
    const vals=Object.fromEntries([...line.matchAll(/\b(dt_ms|gpu_wait_ms|pso_wait_ms|thin_wait_ms|draws|making)=([\d.]+)/g)].map(x=>[x[1],+x[2]]))
    if(Number.isFinite(vals.dt_ms))hitches.push({start:t,end:t,...vals})
  }
  const spans=[1,5,30].map(seconds=>{
    const c=preWindow(mem,end,seconds),h=preWindow(hitches,end,seconds)
    const largest=key=>max(h.map(x=>x[key]).filter(Number.isFinite))
    return {seconds,commitSamples:c.length,headroomMinGiB:c.length?round(Math.min(...c.map(s=>s.free))/2**30):null,
      privateMaxGiB:c.length?round(Math.max(...c.map(s=>s.private))/2**30):null,
      loggedIntervals:h.length,p95Logged:percentile(h.map(x=>x.dt_ms),.95),peakMs:largest('dt_ms'),
      gpuWaitPeak:largest('gpu_wait_ms'),thinWaitPeak:largest('thin_wait_ms'),psoWaitPeak:largest('pso_wait_ms'),
      drawingPeak:largest('draws'),makingPeak:largest('making')}
  })
  const breadcrumb=text.match(/^partial node=(\d+) done=(\d+) count=(\d+) next_unconfirmed=Some\((\d+)\)/m)
  const address=text.match(/^page_va=(0x[\da-f]+)/im)?.[1]
  if(r?.faultAddress&&address)check(r.faultAddress.raw.toLowerCase()===address.toLowerCase(),'Endereços divergentes')
  if(r?.op!==undefined&&breadcrumb)check(+r.op===+breadcrumb[4],'Operações divergentes')
  return {story:path.basename(story),pid,build:r?.build??log.match(/akitox-arc-dx12-[a-f0-9]+/)?.[0],sha256:meta.exe_sha256,
    sources:{core:sha(log),watcher:sha(text),commit:meta.csv_sha256},endUTC:new Date(end).toISOString(),frame:+fail[2],reason:fail[3],dred:head[3]==='true',
    progress:breadcrumb?breadcrumb[2]+'/'+breadcrumb[3]:null,op:breadcrumb?+breadcrumb[4]:null,address:address??null,
    marker:r?.marker??null,mesh:r?.nextUnconfirmedMeshIndirect??null,covering:r?.bufferSample?.coveringResources??null,
    lastBefore:hitches.at(-1),spans}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [reports,to,...stories]=process.argv.slice(2)
  check(stories.length,'Use reports destino pastaDaRodada ...')
  const rows=stories.map(d=>incident(d,reports))
  check(new Set(rows.map(r=>r.sources.watcher)).size===rows.length,'Duplicata')
  fs.writeFileSync(to,JSON.stringify({notes:'Apenas amostras anteriores à notificação. Intervalos do log podem ser filtrados. Esperas independentes. Posição DRED não atribui causa.',rows},null,2)+'\n',{flag:'wx'})
  console.table(rows.map(r=>({story:r.story,frame:r.frame,dred:r.dred,op:r.op,progress:r.progress,headroomGiB:r.spans[1].headroomMinGiB,
    peakMs:r.spans[1].peakMs,gpuWait:r.spans[1].gpuWaitPeak,thinWait:r.spans[1].thinWaitPeak,psoWait:r.spans[1].psoWaitPeak})))
}
