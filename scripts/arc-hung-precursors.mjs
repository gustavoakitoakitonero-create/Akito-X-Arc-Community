// SPDX-License-Identifier: GPL-3.0-or-later
// Bounded diagnostics, no automation or access to title files. Input may
// contain several launcher sessions. Never infer a hang from latency.
import {readFileSync} from 'node:fs'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'

const stamp = l => Date.parse(l.match(/\b\d{4}-\d\d-\d\dT[\d:.]+Z\b/)?.[0])
const number = (s,k) => {
  const val = s.match(new RegExp('\\b'+k+'=(\\d+(?:\\.\\d+)?)\\b'))?.[1]
  return val === undefined ? null : Number(val)
}
const notice = /landing at the removal|in the line at the removal|system headroom after device removal|device removed at fence sentinel|0x887A000[567]\b/i

export function inspectFullHD(text) {
  const sessions=[]
  let session
  for (const l of text.split(/\r?\n/)) {
    const id=l.match(/Akito X Arc build build="AKITO-X-ARC-BUILD-ID:([^;]+);/)
    if(id) {
      session={build:id[1],outputs:new Set(),rtOff:false,hung:false,cut:null,latest:0,events:[]}
      sessions.push(session)
    }
    if(!session)continue
    const size=l.match(/back-buffer block of .*? for a (\d+x\d+) output|the title's output size this run: (\d+x\d+)/)
    if(size) session.outputs.add(size[1]??size[2])
    if(l.includes('LARP_RT=off'))session.rtOff=true
    if(/\b0x887A0006\b/i.test(l)) session.hung=true
    const t=stamp(l)
    if(!Number.isFinite(t))continue
    session.latest=Math.max(session.latest,t)
    if(notice.test(l))session.cut=Math.min(session.cut??Infinity,t)
    const queue=l.match(/\bqueue="?(direct|compute)\b/)?.[1]
    if(l.includes('Arc: headroom band'))session.events.push({t,kind:'memory',band:number(l,'level'),commitMiB:number(l,'commit_mib'),ramMiB:number(l,'ram_mib')})
    if(queue && /Arc: (outstanding fence unchanged|fence advanced again)/.test(l)){
      // Fence values are uint64. Preserve them exactly as strings.
      session.events.push({t,kind:l.includes('advanced again')?'advanced':'waiting',queue,done:l.match(/\bdone=(\d+)/)?.[1],ageMs:number(l,'observed_ms')})
    }
    if(l.includes('hitch: frame interval exceeded threshold')){
      const dt=number(l,'dt_ms')
      if(dt!==null)session.events.push({t,kind:'hitch',dt})
    }
  }
  return sessions.filter(s=>s.outputs.size===1 && s.outputs.has('1920x1080') && s.rtOff).map(s=>{
    const end=s.cut??s.latest+1
    const pre=s.events.filter(e=>e.t<end).sort((a,b)=>a.t-b.t)
    const intervalEnd=s.cut??((pre.findLast(e=>e.kind==='hitch')?.t??s.latest)+1)
    const recent=pre.filter(e=>intervalEnd-e.t<=3000&&e.kind==='hitch')
    const monitored=pre.some(e=>e.kind!=='hitch')
    const warnings=pre.filter(e=>e.kind==='waiting')
    const outstanding={}
    for(const e of pre) {
      if(e.kind==='waiting')outstanding[e.queue]=e
      if(e.kind==='advanced')delete outstanding[e.queue]
    }
    return {
      build:s.build, hung:s.hung, firstNoticeUtc:s.cut===null?null:new Date(s.cut).toISOString(),
      timing:s.cut===null?'end of log only':'before first timestamped notice',
      last3sLoggedIntervals:recent.length, peakLoggedMs:recent.length?recent.reduce((n,x)=>Math.max(n,x.dt),0):null,
      lastMemoryTransition:pre.findLast(e=>e.kind==='memory')??null,
      monitored, warningCount:monitored?warnings.length:null,
      recoveries:monitored?pre.filter(e=>e.kind==='advanced').length:null,
      latestBeforeNoticeMs:s.cut!==null&&warnings.length?end-warnings.at(-1).t:null,
      warningsWithoutObservedRecovery:outstanding,
      excludedFromNotice:s.events.length-pre.length
    }
  })
}

if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const paths=process.argv.slice(2)
  if(!paths.length)throw Error('Expected one or more Akito X Arc logs')
  for(const file of paths){
    const raw=readFileSync(file)
    const sha256=createHash('sha256').update(raw).digest('hex')
    console.log(JSON.stringify({sha256,sessions:inspectFullHD(raw.toString('utf8'))}))
  }
}
