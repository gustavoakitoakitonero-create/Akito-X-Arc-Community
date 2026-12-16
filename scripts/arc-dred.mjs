// SPDX-License-Identifier: GPL-3.0-or-later
// Reads host.rs output. A breadcrumb is a progress boundary, not a fault attribution.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'

// Accept additional QA metadata only for an exact shader identity. Preserve
// the original marker for checks against the next unconfirmed command.
function computeLabel(text) {
  const m=text.match(/^(.* \[compute ([0-9a-f]+)\] .*) cs=([0-9a-f]+) guest_group=(?:unknown|\d+x\d+x\d+) replaced=(?:true|false) fallback=(?:true|false) stores_images=(?:true|false) counted_in_threads=(?:true|false)$/i)
  return m && m[2]===m[3] ? m[1] : text
}

// Diagnostic comparison only. Keep DRED's original VA unchanged. The B580
// hypothesis is documented at github.com/larpcity/larp/pull/4185.
function faultAddress(line, adapter) {
  const va=line.match(/\bpage fault at (0x[0-9a-f]{1,16})\b/i)?.[1]
  if (!va || !BigInt(va)) return
  const raw=BigInt(va)
  const result={raw:va}
  if (adapter?.vendor===0x8086 && adapter.device===0xe20b && raw>=0x800000000000n && raw<0x1000000000000n)
    result.hypothesis48='0x'+(raw|0xffff000000000000n).toString(16)
  return result
}

export function meshIndirect(marker, address) {
  // The host also records mesh-only pipelines. Never infer a missing
  // stage from the list of PSOs associated with the submission.
  const m=marker.match(/^indirect \[mesh ([\da-f]{16})(?:, pixel ([\da-f]{16}))?\] kind=10 max=(\d+) stride=(\d+)(?: mesh_args=(0x[\da-f]{1,16})\+(0x[\da-f]{1,16}) counted=(true|false))?$/i)
  if (!m || +m[3]<1 || +m[3]>0xffffffff || +m[4]<12 || +m[4]>0xffffffff || +m[4]%4) return
  const result={mesh:m[1],...(m[2]?{pixel:m[2]}:{}),max:+m[3],stride:+m[4]}
  if (m[5]) {
    const start=BigInt(m[5]), size=BigInt(m[6]), end=start+size
    if (!start || start%4n || end>0xffffffffffffffffn || size!==(BigInt(m[3])-1n)*BigInt(m[4])+12n) return
    const span=result.argumentSpan={start:m[5],bytes:m[6],counted:m[7]==='true'}
    for (const [key,value] of Object.entries(address??{})) {
      const va=BigInt(value)
      span[key]=va>=start && va<end ? 'within maximum span' : 'outside maximum span'
    }
  }
  return result
}

// Fingerprint the recorded labels, not the binary contents or executed work.
// Keep the logged order and reject truncated arrays or partial labels.
function pipelineContext(text) {
  let labels
  try { labels=JSON.parse(text) } catch { return }
  if (!Array.isArray(labels) || !labels.length ||
      !labels.every(s=>typeof s==='string' && /^\[[a-z]+ [0-9a-f]{16}(?:, [a-z]+ [0-9a-f]{16})*\]$/i.test(s))) return
  return {
    labelsSha256:createHash('sha256').update(JSON.stringify(labels)).digest('hex'),
    labels
  }
}

// Physical buffers, logical shadow extents and scheduled transfers have
// different meanings. Neither a hit nor a miss proves shader behaviour.
function bufferSample(part,address,argument) {
  const meta=part.split(', commands ')[0]
  if (!address || !meta.includes(' va_map=')) return
  if (meta.includes(' va_map=busy')) return {status:'busy'}
  const tag=meta.match(/ va_map=(partial|sample)\.(\d+)\[([^\]]*)\](?=$|[ ,;])/)
  const bad={status:'malformed'}
  if (!tag || meta.split(' va_map=').length!==2) return bad
  const items=tag[3]?tag[3].split('|'):[]
  if (items.length!==+tag[2] || items.length>1025) return bad
  const result={status:tag[1],entries:items.length}
  const ranges=[]
  for (const item of items) {
    const m=item.match(/^(?:(kept|scratch|upload)|(held|[A-Z][A-Za-z]+)\.(\d+))@(0x[\da-f]{1,16})\+(0x[\da-f]{1,16})$/)
    if (!m) return bad
    const start=BigInt(m[4]),bytes=BigInt(m[5]),end=start+bytes
    if (!start || !bytes || end>0xffffffffffffffffn) return bad
    const scope=m[1]?'resource':m[2]==='held'?'logicalShadow':'scheduled'
    ranges.push({start,end,record:{scope,kind:m[1]??m[2],shadow:m[3],start:m[4],bytes:m[5]}})
  }
  if (argument) {
    const at=BigInt(argument.start), limit=at+BigInt(argument.bytes)
    result.coveringResources=ranges.flatMap(({start,end,record:r})=>
      r.scope==='resource' && start<=at && limit<=end
        ? [{kind:r.kind,start:r.start,bytes:r.bytes,offset:(at-start).toString()}] : [])
  }
  for (const [key,str] of Object.entries(address)) {
    const va=BigInt(str)
    const matches=[]
    let nearest, gap
    for (const {start,end,record} of ranges) {
      if (va>=start && va<end) matches.push(record)
      else {
        const distance=va<start?start-va:va-end+1n
        if (gap===undefined || distance<gap) {
          gap=distance
          nearest={...record,distanceBytes:distance.toString()}
        }
      }
    }
    result[key]={matches,...(!matches.length && nearest?{nearest}:{})}
  }
  return result
}

function stops(line, flights, address) {
  const [header,...parts]=line.split('; a list stopped at command ')
  const count=header.match(/sent ahead of (\d+) lists/)?.[1]
  const progress=[...header.matchAll(/"(\d+)\/(\d+) (?:Some\((\d+)\)|None)"/g)]
  const rows=[]
  for (const part of parts) {
    const stop=part.match(/^(\d+) of (\d+) \(op (\d+)\)/)
    if (!stop) continue
    const [,done,length,op]=stop.map(Number)
    if (!done || done>=length) continue
    const row={done,length,op}
    const meta=part.match(/; without SetMarker=(\d+), matched=(?:Some\((\d+)\)|None)/)
    const candidates=progress.filter(m=>+m[1]===done && +m[2]===length)
    if (meta) {
      if (+meta[1]<=done) row.withoutSetMarker=+meta[1]
      if (meta[2] && row.withoutSetMarker!==undefined && candidates.some(x=>x[3]===meta[2]))
        row.listIndex=+meta[2]
    } else if (candidates.length===1 && candidates[0][3] && !header.includes('no list association')) {
      row.listIndex=+candidates[0][3]
    }
    const binding=part.match(/submission=(\d+) queue=(\S+) target_fence=(\d+) slot=(\d+)/)
    if (row.listIndex!==undefined && binding)
      row.origin={submission:binding[1],queue:binding[2],targetFence:binding[3],slot:+binding[4]}
    const list=part.match(/ host_list_id=(\d+)/)
    if (row.listIndex!==undefined && list && list[1]!=='0') row.hostListId=list[1]
    const res=part.match(/list_resources textures=(\d+) kept=(\d+) shadows=(\d+) upload_bytes=(\d+)/)
    if (res) row.resources={textures:+res[1],kept:+res[2],shadows:+res[3],uploadBytes:+res[4]}
    // The prelude snapshot and the later queue listing are taken under different locks.
    const flight=count && +count===flights.length && flights[row.listIndex]
    if (flight && (!row.origin || Object.keys(row.origin).every(k=>row.origin[k]===flight.origin[k]))) {
      row.origin=flight.origin
      row.matched=flight.text
      row.computeBindings=flight.bindings
      if (flight.context) row.recordedPipelineContext=flight.context
    }
    const ops=[...part.matchAll(/; command (\d+) \(op (\d+)\): ([^;]+)/g)]
    row.sequence=ops.map(x=>+x[2])
    row.positions=ops.map(x=>+x[1])
    const window=ops.flatMap(([,pos,kind,label])=>{
      const v=computeLabel(label).match(/^(indirect|dispatch) \[compute ([0-9a-f]+)\] (?:kind=(\d+) max=(\d+) stride=(\d+)|groups=(\d+x\d+x\d+)(?: base=\d+)?)$/i)
      if (!v || (v[1]==='indirect' ? kind!=='5'||!v[3] : kind!=='6'||!v[6])) return []
      return [{position:+pos,operation:v[1],shader:v[2],...(v[6]?{groups:v[6]}:{kind:+v[3],max:+v[4],stride:+v[5]})}]
    })
    if (window.length && row.origin) row.recordedComputeWindow=window
    // Recorded neighbours need not have run. Use only their exact per-command
    // argument spans, never infer a contiguous allocation across the gaps.
    if (row.origin && new Set(row.positions).size===ops.length) {
      const meshes=ops.flatMap(([,pos,kind,label])=>{
        if (kind!=='5' || +pos>=length) return []
        const mesh=meshIndirect(label.trim(),address)
        return mesh?.argumentSpan?[{position:+pos,...mesh}]:[]
      })
      if (meshes.length) row.recordedMeshWindow=meshes
    }
    const match=ops.find(x=>+x[1]===done && +x[2]===op)
    const next=part.match(/next unconfirmed op (\d+) \[([^\r\n;]+)\](?:;|$)/)
    if (match) row.marker=match[3].trim()
    if (match && next && +next[1]===op && row.marker===next[2] && op===5 && row.origin &&
        ops.filter(x=>+x[1]===done).length===1) {
      const mesh=meshIndirect(row.marker,address)
      if (mesh) row.nextUnconfirmedMeshIndirect=mesh
    }
    if (match && next && +next[1]===op && row.marker===next[2] && op===6 && row.origin) {
      const id=computeLabel(row.marker).match(/^dispatch \[compute ([0-9a-f]+)\] groups=(\d+x\d+x\d+)(?: base=\d+)?$/i)
      if (id) row.nextUnconfirmedDispatch={shader:id[1],groups:id[2]}
    }
    if (row.origin && row.hostListId) {
      const sample=bufferSample(part,address,row.nextUnconfirmedMeshIndirect?.argumentSpan)
      if (sample) row.bufferSample=sample
    }
    rows.push(row)
  }
  return rows
}

export function collectIncidents(text) {
  const incidents=[]
  let s={}, flights=[], primary=null
  const selected=new Map()
  for (const [i,l] of text.split(/\r?\n/).entries()) {
    const time=l.match(/\b\d{4}-\d\d-\d\dT[\d:.]+Z\b/)?.[0]
    if (l.includes('Akito X Arc build build=')) {
      primary=null
      selected.clear()
      s={build:l.match(/BUILD-ID:([^;]+)/)?.[1]}
      flights=[]
    }
    if (l.includes('only rendered frames enabled')) s.renderOnly=true
    if (l.includes('frame generation versions none')) s.noFsrFg=true
    if (l.includes('DRED: requested')) s.dred=true
    // A subsystem name ("dlss") is not proof that an NVIDIA path ran.
    if (l.includes('DLSS not there: no NGX core')) s.ngxMissing=true
    const adapter=l.match(/D3D12 adapter confirmed .*vendor=(\d+) device=(\d+)/)
    if (adapter) s.adapter={vendor:+adapter[1],device:+adapter[2]}
    if (l.includes('[stdout] settings ')) {
      for (const [,key,value] of l.matchAll(/\b(upscaler|upscaler_mode|reflex|ray_reconstruction)=(\w+)/g))
        (s.requested??={})[key]=value
    }
    const preset=l.match(/XeSS: the title.*preset="([^"]+)"/)
    if (preset) s.xessPreset=preset[1]
    if (l.includes('XeSS: context initialised') && /result=0, success/.test(l)) s.xessInitUtc=time
    // Reporting order is not causality. Never classify a XeSS result as a
    // DXGI removal or replace the first actual HRESULT with a map error.
    if (l.includes('ERROR larp_gpu::xess: XeSS: Unable to map buffer'))
      s.firstXessMapError??={utc:time,line:i+1,afterRemovalNotice:!!s.firstRemoved}
    const xe=l.match(/ERROR larp_gpu::xess: XeSS: a call failed; .*what="([^"]+)" result=(-\d+)\b/)
    if(xe)s.firstXessCallError??={utc:time,line:i+1,stage:xe[1],result:+xe[2],afterRemovalNotice:!!s.firstRemoved}
    if (l.includes('host queues: true async compute queue enabled')) s.asyncQueue=true
    if (l.includes('host ray tracing: on,')) s.hostRt=true
    if (l.includes('host ray tracing: LARP_RT=off, rays trace against an empty TLAS')) s.emptyTlasRequested=true
    const ram=l.match(/avail_commit_mb=(\d+) avail_phys_mb=(\d+)/)
    if (ram) Object.assign(s,{commitMiB:+ram[1],physMiB:+ram[2],sampleUtc:time})
    if (!time) continue
    // The translator may emit different DXIL for the same program. Track the
    // replacement selected by apply(), not just files present on disk.
    const applied=l.match(/larp_gpu::shader_replace: shader replaced hash="([0-9a-f]{16})" stage="compute" .*? size=(\d+) blake3=([0-9a-f]{16})\b/)
    if (applied) {
      const [,id,size,digest]=applied
      const old=selected.get(id)
      selected.set(id,old && old.blake3Prefix!==digest ? {conflicting:true} : {blake3Prefix:digest,bytes:+size})
    }
    const ready=l.match(/larp_gpu::pipeline::make: pipelines: the title's render phases are built, .*queued_at_its_start=(\d+) ms=(\d+)/)
    if (ready) s.renderReady={utc:time,initialPending:+ready[1],waitMs:+ready[2]}
    const banner=l.match(/larp_gpu::pipeline::make: pipelines: banner hidden after queue drained last_made=(\d+) last_total=(\d+) batch_finished=(\d+) waiting=0\b/)
    if (banner) s.lastBannerDrained={utc:time,lastRequested:+banner[1],totalRequested:+banner[2],finishedSample:+banner[3]}
    const source=l.match(/\b(?:WARN|ERROR) larp_gpu::(\w+(?:::\w+)*): .*0x887a0005\b/i)
    if (source) s.firstRemoved??={utc:time,module:source[1],line:i+1}
    const fence=l.match(/ERROR larp_gpu::host: host GPU device removed at fence sentinel \[(\d+), (\d+)\] after /)
    if (fence && fence.slice(1).includes('18446744073709551615')) {
      s.removedFences={graphics:fence[1],compute:fence[2],utc:time}
      s.firstRemoved??={utc:time,module:'host',line:i+1}
    }
    if (l.includes('larp_gpu::draw: B580: first mesh recorded with binding refresh')) s.meshRebindUtc=time
    // Logged once at descriptor creation. There is no descriptor index or
    // submission identity here, so never attach it to an individual dispatch.
    const empty=l.match(/WARN larp_gpu::descriptor::host: unordered buffer view: the host would refuse it, left null format=39 first=(\d+) count=0 stride=0 raw=true width=(\d+)\b/)
    if(empty && !s.firstRemoved) s.emptyRawUav??={utc:time,line:i+1,first:+empty[1],widthBytes:+empty[2]}
    const skipped=l.match(/WARN larp_gpu::list: indirect execution: dropped .*?stride=(\d+) args=\[\[(\d+),/)
    if (skipped) {
      const warning={utc:time,stride:+skipped[1],kind:+skipped[2]}
      const reason=l.match(/\breason=([A-Za-z]+)/)
      const list=l.match(/\bhost_list=Some\((\d+)\)/)
      if (reason) warning.reason=reason[1]
      const spans=l.match(/\boffset=(\d+) bytes=(\d+) argument_width=(None|Some\(\d+\)) count_offset=(\d+) count_width=(None|Some\(\d+\))/)
      if (spans) {
        const width=w=>w==='None'?null:w.slice(5,-1)
        warning.declared={offset:spans[1],bytes:spans[2],width:width(spans[3]),countOffset:spans[4],countWidth:width(spans[5])}
        warning.afterRemovalNotice=Boolean(s.firstRemoved)
      }
      if (list && list[1]!=='0') warning.hostListId=list[1]
      s.indirectWarnings??=[]
      s.indirectWarnings.push(warning)
    }
    if (l.includes('WARN larp_gpu::host: hitch: frame interval exceeded threshold')) {
      const metrics=[...l.matchAll(/\b(dt_ms|present_ms|prep_ms|pre_prep_ms|gpu_wait_ms|frame_wait_ms|heapfeed_ms|thin_wait_ms|pso_wait_ms|draws|making|dlssfg_ms)=([\d.]+)/g)]
      s.lastHitch={utc:time,...Object.fromEntries(metrics.map(m=>[m[1],+m[2]]))}
    }
    if (!l.includes('ERROR larp_gpu::host:')) continue
    const headroom=l.match(/system headroom after device removal commit_bytes=(\d+) physical_bytes=(\d+)/)
    if (headroom) s.postRemovalHeadroom={utc:time,commitBytes:+headroom[1],physicalBytes:+headroom[2]}
    if (l.includes('DRED at device removal')) s.fallbackDred={utc:time,
      flightLineAvailable:!l.includes('flight line unavailable'),hasBreadcrumbNodes:/breadcrumbs \(done\/count, list\) \["/.test(l)}
    if (l.includes('no list for the copy queue; device removed:')) s.failureSite='copyQueueList'
    if (l.includes('landing at the removal:')) flights=[]
    const f=l.match(/(landing at the removal, submission (\d+) \((.+?) queue, fence (\d+)\), list (\d+) \(\d+ of \d+ as they run\)): (?:\d+ commands noted, )?pipelines /)
    if (f) flights.push({text:f[1],origin:{submission:f[2],queue:f[3],targetFence:f[4],slot:+f[5]},
      context:pipelineContext(l.slice(f.index+f[0].length)),
      bindings:[...new Set([...l.matchAll(/\[compute (\w+)\]/g)].map(x=>x[1]))]})
    const dx=l.match(/DXGI process memory after device removal local_usage_bytes=(\d+) local_budget_bytes=(\d+) shared_usage_bytes=(\d+) shared_budget_bytes=(\d+)/)
    if (dx) s.afterRemoval={utc:time,localBytes:+dx[1],localBudgetBytes:+dx[2],sharedBytes:+dx[3],sharedBudgetBytes:+dx[4]}
    const cpu=l.match(/device removal: the submitting thread was (.*?) \((\d+) submissions started and not finished\), of (\d+) lists, for ([\d.]+) ms; pipelines: ([^;]+)/)
    if (cpu) s.submitter={phase:cpu[1],outstanding:+cpu[2],lists:+cpu[3],ms:+cpu[4],
      cpuCreation:cpu[5]==='no creation running'?false:cpu[5].includes('make of ')?true:undefined}
    if (l.includes('breadcrumbs (done/count, list)') || l.includes('page fault at')) {
      const address=faultAddress(l,s.adapter)
      if (address) s.faultAddress=address
      const rows=stops(l,flights,address)
      for (const row of rows) {
        for (const cmd of row.recordedComputeWindow??[]) {
          const replacement=selected.get(cmd.shader)
          if (replacement) cmd.replacementSelected=replacement
        }
        // A shared recording ID is context only. A rejected call never became a breadcrumb.
        if (row.hostListId && s.indirectWarnings) {
          const matches=s.indirectWarnings.flatMap((w,i)=>w.hostListId===row.hostListId?[i]:[])
          if (matches.length) row.warningIndicesOnSameList=matches
        }
      }
      s.dredLine=i+1
      s.fault=!!s.fault || l.includes('page fault at')
      s.partialLists=rows
    }
    if (/0x887A0006\b/i.test(l)) {
      const {partialLists,...row}=s
      if (partialLists?.length===1) Object.assign(row,partialLists[0])
      else if (partialLists) row.partialLists=partialLists
      const report={...row,at:time,line:i+1}
      // A fatal host error terminates this core. Concurrent workers may
      // all log HUNG on the same removal. Only group a delimited run,
      // and keep late DRED snapshots separate from the first observation.
      if (primary && time && Date.parse(time)>=Date.parse(primary.at)
          && Date.parse(time)-Date.parse(primary.at)<1000) {
        ;(primary.concurrentReports??=[]).push(report)
      } else {
        incidents.push(report)
        primary=s.build && time ? report : null
      }
      s={}
      selected.clear()
      flights=[]
    }
  }
  return incidents
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const data=fs.readFileSync(process.argv[2])
  const logSha256=createHash('sha256').update(data).digest('hex').toUpperCase()
  const incidents=collectIncidents(data.toString('utf8'))
  console.log(JSON.stringify({logSha256,incidents},null,2))
  if (!incidents.length) process.exitCode=1
}
