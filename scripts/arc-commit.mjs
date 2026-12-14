// SPDX-License-Identifier: GPL-3.0-or-later
// Forensics only. Keep aborts out of arc-session and regular benchmark metrics.
import {readFileSync} from 'node:fs'
import {createHash} from 'node:crypto'
import {basename} from 'node:path'
import {pathToFileURL} from 'node:url'
import {collectIncidents} from './arc-dred.mjs'

const sha = bytes => createHash('sha256').update(bytes).digest('hex').toUpperCase()
const valid = x => Number.isSafeInteger(x) && x>=0

export function memorySamples(csv, meta) {
  const [header,...rows] = csv.trimEnd().split(/\r?\n/)
  const names=header.split(',')
  const fast=meta.series==='commit'
  const hz=fast?10:1
  if (!rows.length || new Set(names).size!==names.length || meta.target!=='Core' ||
      !valid(meta.pid) || !meta.pid || meta.rows!==rows.length || !valid(meta.requested_s) ||
      rows.length>meta.requested_s*hz || !/^[0-9A-F]{64}$/.test(meta.exe_sha256) ||
      !(meta.complete===true && meta.exit_code===0 && rows.length===meta.requested_s*hz ||
        meta.complete===false && (meta.exit_code===8 || (fast && meta.exit_code===0 && rows.length<meta.requested_s*hz))) ||
      (fast && (meta.nominal_hz!==10 || meta.csv_sha256!==sha(csv)))) throw Error('Metadados inválidos')
  let prev=0, elapsed=0
  return rows.map(line=>{
    const fields=line.split(',')
    if (fields.length!==names.length) throw Error('Amostra truncada')
    const r=Object.fromEntries(names.map((k,i)=>[k,/^\d+$/.test(fields[i])?Number(fields[i]):null]))
    const start=r.utc_ms, end=fast?r.end_utc_ms:start
    const used=r.system_commit_bytes, limit=r.system_commit_limit_bytes, free=r.system_commit_headroom_bytes
    if (r.pid!==meta.pid || ![start,end,r.elapsed_ms,used,limit,free,r.private_commit_bytes].every(valid) ||
       !limit || used+free!==limit || start<=prev || end<start || r.elapsed_ms<=elapsed ||
       (fast && ![r.kernel_paged_bytes,r.kernel_nonpaged_bytes].every(valid)))
       throw Error('PID, ordem ou memória inválidos')
    prev=end
    elapsed=r.elapsed_ms
    return {start,end,free,limit,used,private:r.private_commit_bytes,
      paged:r.kernel_paged_bytes,nonpaged:r.kernel_nonpaged_bytes}
  })
}

// Treat any query spanning the boundary millisecond as ambiguous. Older 1 Hz
// captures carry only the timestamp of the row, not the end of its queries.
export function around(samples, incidents) {
  const matches=incidents.filter(i=>{
    const t=Date.parse(i.firstRemoved?.utc)
    return t>=samples[0].start && t<=samples.at(-1).end
  })
  if(matches.length!==1)throw Error('Sem correspondência temporal única com o primeiro DEVICE_REMOVED')
  const incident=matches[0], t=Date.parse(incident.firstRemoved.utc)
  const before=samples.filter(r=>r.end<t && r.start>=t-5000)
  const after=samples.filter(r=>r.start>t && r.end<=t+5000)
  const minimum=rows=>rows.reduce((a,b)=>!a||a.free>b.free?b:a,null)
  const nearest=before.at(-1)
  const point=r=>r?{start_ms:r.start-t,end_ms:r.end-t,headroom_bytes:r.free,private_bytes:r.private,limit_bytes:r.limit}:null
  const steps=before.slice(1).map((r,i)=>{
    const p=before[i]
    return {from_ms:p.start-t,to_ms:r.end-t,headroom_drop_bytes:p.free-r.free,
      system_growth_bytes:r.used-p.used,limit_delta_bytes:r.limit-p.limit,
      private_delta_bytes:r.private-p.private,
      kernel_paged_delta_bytes:valid(r.paged)&&valid(p.paged)?r.paged-p.paged:null,
      kernel_nonpaged_delta_bytes:valid(r.nonpaged)&&valid(p.nonpaged)?r.nonpaged-p.nonpaged:null}
  })
  return {first_removed:incident.firstRemoved,hung_utc:incident.at,build:incident.build,
    empty_raw_uav:incident.emptyRawUav,
    unconfirmed_dispatch:incident.nextUnconfirmedDispatch,window_each_side_ms:5000,
    before_samples:before.length,after_samples:after.length,
    ambiguous_samples:samples.filter(r=>r.start<=t&&r.end>=t).length,
    nearest_before:point(nearest),minimum_before:point(minimum(before)),minimum_after:point(minimum(after)),
    largest_fall_before:steps.filter(x=>x.headroom_drop_bytes>0).sort((a,b)=>b.headroom_drop_bytes-a.headroom_drop_bytes)[0]??null}
}

// The supervisor may end the process before the device reports removal.
// Never treat either the last interval or the guard time as a DRED timestamp.
export function aroundGuard(rows, lastFrame, guard) {
  const t=Date.parse(lastFrame), stop=Date.parse(guard)
  if (!(rows.length && rows[0].start<=t && t<stop && stop<=rows.at(-1).end && stop-t<=10000))
    throw Error('Cronologia da interrupção inválida')
  const before=rows.filter(r=>r.end<t && r.start>=t-5000)
  const gap=rows.filter(r=>r.start>t && r.end<stop)
  const after=rows.filter(r=>r.start>stop && r.end<=stop+5000)
  const minimum=a=>a.reduce((x,r)=>!x||r.free<x.free?r:x,null)
  const base=before.at(-1)
  if(!base || t-base.end>1000) throw Error('Sem referência próxima do último intervalo')
  const point=r=>r?{ms_after_frame:r.start-t,ms_after_guard:r.start-stop,headroom_bytes:r.free,
    private_bytes:r.private,delta_private_bytes:r.private-base.private,delta_limit_bytes:r.limit-base.limit,
    delta_system_bytes:r.used-base.used}:null
  const window=rows.filter(r=>r.start>=base.start && r.end<=stop+5000)
  const maxGap=window.slice(1).reduce((n,r,i)=>Math.max(n,r.start-window[i].end),0)
  return {lastFrame,guard,max_sample_gap_ms:maxGap,reference:point(base),before_min:point(minimum(before)),
    between_min:point(minimum(gap)),after_min:point(minimum(after)),
    note:'Último intervalo registrado e evento do supervisor. Amostras sobrepostas excluídas. Sem atribuição de causa ou horário de falha da GPU.'}
}

function compare(path,lines,incidents) {
  const m=basename(path).match(/^arc-(Core|Commit)-\d+-(\d+)\.csv$/)
  if(!m)throw Error('Nome de telemetria inválido')
  const meta=JSON.parse(readFileSync(path.slice(0,-4)+'.json','utf8'))
  const fast=meta.series==='commit'
  if (+m[2]!==meta.pid || (m[1]==='Commit')!==fast)throw Error('Identidade da coleta incompatível')
  const data=readFileSync(path,'utf8')
  const rows=memorySamples(data,meta)
  const window=around(rows,incidents)
  const prior=lines.slice(0,window.first_removed.line)
  const launch=prior.findLastIndex(l=>l.startsWith('[launcher] Play '))
  const pkg=prior[launch]?.match(/\\out\\(Arc-DX12-[A-Za-z0-9-]+)\\AkitoXArcCore\.exe\s*$/)?.[1]
  const start=prior.slice(launch).find(l=>l.includes('Akito X Arc build build='))
  const when=Date.parse(start?.match(/\d{4}-\d\d-\d\dT[\d:.]+Z/)?.[0])
  if(!pkg || !Number.isFinite(when) || when>rows[0].start)throw Error('Início do núcleo incompatível')
  const file=new URL('../out/'+pkg+'/SHA256.csv',import.meta.url)
  const expected=readFileSync(file,'utf8').match(/^"AkitoXArcCore\.exe","([A-F0-9]{64})",/m)?.[1]
  if (expected!==meta.exe_sha256) throw Error('Núcleo incompatível com o manifesto')
  return {file:basename(path),package:pkg,pid:meta.pid,complete:meta.complete,exit_code:meta.exit_code,
    exe_sha256:expected,csv_sha256:sha(data),timing:fast?'bounded':'approximate',...window}
}

if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const [logPath,...files]=process.argv.slice(2)
  if(!files.length) throw Error('Uso: node scripts/arc-commit.mjs launcher.log arc-Core-*.csv [arc-Commit-*.csv]')
  const log=readFileSync(logPath,'utf8')
  const lines=log.split(/\r?\n/), incidents=collectIncidents(log)
  console.log(JSON.stringify({scope:'Correlação temporal pelo manifesto e primeiro aviso. Sem atribuição de causa ou validação de gameplay.',
    log_sha256:sha(log),windows:files.map(f=>compare(f,lines,incidents))},null,2))
}
