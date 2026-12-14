// SPDX-License-Identifier: GPL-3.0-or-later
// LARP_CARD_TIMES is a rolling set of delayed GPU timestamps. Keep complete
// reporting periods only. A queue gap and its breakdown describe the same time.
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import {pathToFileURL} from 'node:url'

const prefix="the card's time by what ran (LARP_CARD_TIMES), per frame over "
const round=x=>Number(x.toFixed(4))
const iso=x=>new Date(x).toISOString()
const header=/^(\d+) frames: graphics queue (\d+\.\d+) ms in \d+ kinds, compute queue (\d+\.\d+) ms in \d+ kinds, (\d+\.\d+) marks not taken \(list full\); the heaviest as ms a frame \(stretches a frame, the longest stretch in ms\): /
const separator=/; the draws of all pipelines by their last stage's program \(the pixel program where there is one\), the heaviest thirty of (\d+) as ms a frame: ?/

function parse(line) {
  const time=Date.parse(line.split(' ',1)[0])
  const data=line.slice(line.indexOf(prefix)+prefix.length)
  const h=data.match(header)
  if(!h || !Number.isFinite(time) || +h[1]<1) throw Error('invalid card time header')
  const parts=data.slice(h[0].length).split(separator)
  if(parts.length!==3) throw Error('invalid card time breakdown')
  const items=[]
  for(const [section,list] of [['zone',parts[0]],['lastStage',parts[2]]]) {
    const seen=new Set()
    for(const s of list ? list.split('; ') : []) {
      const m=s.match(section==='zone' ? /^(.+) (\d+\.\d+) \((\d+\.\d+), (\d+\.\d+)\)$/ : /^(.+) (\d+\.\d+)$/)
      if(!m || seen.has(m[1])) throw Error('invalid or duplicate card time item: '+s)
      seen.add(m[1])
      const compute=m[1].endsWith(' (compute queue)')
      const name=m[1].replace(/ \(compute queue\)$/,'')
      const kind=section==='lastStage'?section:name.startsWith('between lists')?'interval':'work'
      items.push({kind,name,queue:kind==='lastStage'?'combined':compute?'compute':'graphics',
        ms:+m[2],longest:m[4]===undefined?null:+m[4],stretches:m[3]===undefined?null:+m[3]})
    }
    if(section==='lastStage' && seen.size!==Math.min(30,+parts[1])) throw Error('incomplete last stages')
  }
  return {time,frames:+h[1],graphicsMs:+h[2],computeMs:+h[3],missedPerFrame:+h[4],items}
}

export function cardTimes(log,startUTC,endUTC,{detail=false}={}) {
  const start=Date.parse(startUTC), end=Date.parse(endUTC)
  if(!(start<end) || !startUTC.endsWith('Z') || !endUTC.endsWith('Z')) throw Error('invalid UTC window')
  const periods=[], totals=new Map()
  let prev,pending
  for(const line of log.split(/\r?\n/)) {
    if(line.includes("the title's frame in the layer (LARP_CARD_TIMES)") && pending) {
      const m=line.match(/per frame over (\d+) frames: .*?ExecuteCommandLists (\d+\.\d+) \((\d+\.\d+), (\d+\.\d+)\)/)
      const delta=Date.parse(line.split(' ',1)[0])-prev
      if(m && +m[1]===pending.frames && delta>=0 && delta<1000) {
        pending.executeCpuMs=+m[2]
        pending.executeCalls=+m[3]
      }
      pending=undefined
    }
    if(!line.includes(prefix)) continue
    pending=undefined
    const r=parse(line)
    if(r.time<=prev) throw Error('unordered card times')
    if(prev>=start && r.time<=end) {
      const {items,time,...values}=r
      pending={start:iso(prev),end:iso(time),...values,
        ...(detail?{items}:{}),
        readbackEstimateMs:items.find(x=>x.queue==='graphics' && x.name.startsWith("between lists: the lists' read-backs"))?.ms??null,
        topWork:items.filter(x=>x.kind==='work').slice(0,3).map(({stretches,...row})=>row)}
      periods.push(pending)
      for(const {name,kind,queue,ms,longest} of items) {
        const key=JSON.stringify([name,kind,queue])
        const t=totals.get(key)??{name,kind,queue,frames:0,total:0,longest}
        t.frames+=r.frames
        t.total+=r.frames*ms
        if(longest!==null) t.longest=Math.max(t.longest,longest)
        totals.set(key,t)
      }
    }
    prev=r.time
  }
  if(!periods.length) throw Error('no complete GPU reporting period')
  const frames=periods.reduce((sum,r)=>sum+r.frames,0)
  const mean=k=>round(periods.reduce((sum,r)=>sum+r.frames*r[k],0)/frames)
  const ranked=Array.from(totals.values(),({total,frames:n,...row})=>({...row,
    visibleFrames:n,visibleShare:round(n/frames),reportedContributionMs:round(total/frames),whenListedMs:round(total/n)
  })).sort((a,b)=>b.reportedContributionMs-a.reportedContributionMs)
  return {logSHA256:createHash('sha256').update(log).digest('hex'),requested:[iso(start),iso(end)],
    covered:[periods[0].start,periods.at(-1).end],frames,graphicsMs:mean('graphicsMs'),computeMs:mean('computeMs'),
    missedPerFrame:mean('missedPerFrame'),
    executeCpuMs:periods.every(x=>Number.isFinite(x.executeCpuMs))?mean('executeCpuMs'):null,
    executeCalls:periods.every(x=>Number.isFinite(x.executeCalls))?mean('executeCalls'):null,
    periods,
    note:'Timestamps assíncronos na janela de relatórios completos. Filas podem se sobrepor. Intervalos e suas subdivisões, trabalho e estágios finais não são aditivos. Os rankings omitem itens fora do top 40/30. Contribuições usam apenas valores publicados, ponderados por quadros. Zero arredondado não exclui perdas. Sem medição de FPS exibido.',
    ...Object.fromEntries(['work','interval','lastStage'].map(k=>[k,ranked.filter(x=>x.kind===k)]))}
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [file,start,end,out]=process.argv.slice(2)
  const report=cardTimes(fs.readFileSync(file,'utf8'),start,end)
  if(out) fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n',{flag:'wx'})
  console.log(report.covered,report.frames,report.graphicsMs,report.computeMs,report.missedPerFrame)
  for(const k of ['work','interval','lastStage']) for(const r of report[k].slice(0,8))
    console.log(k,r.queue,r.reportedContributionMs,r.visibleShare,r.name)
}
