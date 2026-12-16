// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {collectIncidents} from '../../scripts/arc-dred.mjs'

const error='[stderr] 2026-12-12T14:48:47.600517Z ERROR larp_gpu::host: '
const fatal=error+'device removed (0x887A0006)'
test('preserve XeSS messages independently of device loss and across sessions',()=>{
  const xess=error.replace('host:', 'xess:')+'XeSS: '
  const map=xess+'Unable to map buffer'
  const api=xess+'a call failed; output missing what="executing" result=-1000, unknown internal failure'
  const heaps=error.replace('host:', 'heaps:')+'failed HRESULT(0x887A0005)'
  const hitch=error.replace('ERROR','WARN')+'hitch: frame interval exceeded threshold prep_ms=9.8 pre_prep_ms=1.6 gpu_wait_ms=35.1'
  const [a,b,c]=collectIncidents([hitch,map,api,heaps,fatal,heaps,map,fatal,fatal].join('\n'))
  assert.equal(a.firstXessCallError.result,-1000)
  assert.equal(a.firstXessCallError.stage,'executing')
  assert.equal(a.firstXessMapError.afterRemovalNotice,false)
  assert.equal(a.firstRemoved.module,'heaps')
  assert.equal(a.lastHitch.gpu_wait_ms,35.1)
  assert.equal(a.lastHitch.prep_ms,9.8)
  assert.equal(b.firstXessMapError.afterRemovalNotice,true)
  assert.equal(b.firstXessCallError,undefined)
  assert.equal(c.firstXessMapError,undefined)
})
test('sentinel preserves 64-bit values and the first observed removal site',()=>{
  const first=error+'host GPU device removed at fence sentinel [18446744073709551615, 901] after 1 submissions sent ahead of 1 lists'
  const earlier=error.replace('host:', 'texheap:')+'failed HRESULT(0x887A0005)'
  const warning=error.replace('ERROR larp_gpu::host:', 'WARN larp_gpu::list:')+
      'indirect execution: dropped (once per signature and cause) stride=12 args=[[2, 13, 0, 0]] reason=Rewrite host_list=Some(84529) offset=0 bytes=12 argument_width=Some(64) count_offset=0 count_width=None'
  const r=parse(earlier,warning,first)
  assert.equal(r.firstRemoved.module,'texheap')
  assert.equal(r.removedFences.graphics,'18446744073709551615')
  assert.equal(r.indirectWarnings[0].afterRemovalNotice,true)
  assert.equal(r.indirectWarnings[0].declared.width,'64')
  assert.equal(r.indirectWarnings[0].declared.countWidth,null)
  assert.equal(parse(first).firstRemoved.module,'host')
  assert.equal(parse(first.replace('1615,','1614,')).firstRemoved,undefined)
})
test('empty raw UAV is only pre-removal context and cannot carry over to a later run',()=>{
  const warn='2026-12-12T14:48:38.600000Z WARN larp_gpu::descriptor::host: unordered buffer view: the host would refuse it, left null format=39 first=10405088 count=0 stride=0 raw=true width=182452224'
  const removed=error+'failure 0x887A0005'
  const [a,b,c]=collectIncidents([build,warn,removed,fatal,build,warn.replace('count=0','count=4'),removed,fatal,build,removed,warn,fatal].join('\n'))
  assert.equal(a.emptyRawUav.widthBytes,182452224)
  assert.equal(a.emptyRawUav.first,10405088)
  assert.equal(a.nextUnconfirmedDispatch,undefined)
  assert.equal(b.emptyRawUav,undefined)
  assert.equal(c.emptyRawUav,undefined)
})
const build='Akito X Arc build build="AKITO-X-ARC-BUILD-ID:akitox-arc-dx12-hung-03;"'
const landing=error+'landing at the removal, submission 4067 (graphics queue, fence 4223), list 21 (22 of 33 as they run): pipelines ["[compute cafe1234]"]'
const label='dispatch [compute cafe1234] groups=3x4x5'
const shifted='; a list stopped at command 178 of 391 (op 6); without SetMarker=89, matched=Some(0) submission=4067 queue=graphics target_fence=4223 slot=21 list_resources textures=1 kept=2 shadows=3 upload_bytes=1024, commands 174..183 between its barriers: next unconfirmed op 6 ['+label+']; command 178 (op 6): '+label
const header=error+'host GPU device removed after 1 submissions sent ahead of 1 lists; breadcrumbs (done/count, list) '
const legacy='; a list stopped at command 89 of 198 (op 6), commands 46..144 between its barriers:; command 88 (op 5): no marker; command 89 (op 6): no marker'
const marked=header+'["178/391 Some(0)"]'+shifted
test('one delimited fatal event with concurrent host reports preserves later evidence',()=>{
  const rows=collectIncidents([build,fatal,error+'DRED at device removal flight line unavailable',fatal,fatal,build,fatal].join('\n'))
  assert.equal(rows.length,2)
  assert.equal(rows[0].line,2)
  assert.deepEqual(rows[0].concurrentReports.map(r=>r.line),[4,5])
  assert.equal(rows[0].concurrentReports[0].fallbackDred.flightLineAvailable,false)
  assert.equal(rows[1].concurrentReports,undefined)
})
const parse=(...lines)=>collectIncidents([...lines,fatal].join('\r\n'))[0]
test('arc grid labels retain the exact DRED match and reject conflicting shader IDs',()=>{
  const extra=' cs=cafe1234 guest_group=8x8x1 replaced=false fallback=false stores_images=true counted_in_threads=false'
  const m=marked.replaceAll(label,label+extra)
  assert.deepEqual(parse(m).nextUnconfirmedDispatch,{shader:'cafe1234',groups:'3x4x5'})
  assert.equal(parse(m).recordedComputeWindow[0].shader,'cafe1234')
  assert.equal(parse(m.replaceAll('cs=cafe1234','cs=beef')).nextUnconfirmedDispatch,undefined)
  assert.equal(parse(m.replace(extra,'')).nextUnconfirmedDispatch,undefined)
})
const b580='D3D12 adapter confirmed name=Intel Arc B580 vendor=32902 device=57867'
const mesh='indirect [mesh 9f1f95875944d82a, pixel f710ed8f1038035e] kind=10 max=1 stride=12'
const indirect=marked.replaceAll('op 6','op 5').replaceAll(label,mesh)
  .replace('breadcrumbs','page fault at 0x80002754e000; breadcrumbs')
const ranged=indirect.replaceAll(mesh,mesh+' mesh_args=0xffff80002754e000+0xc counted=false')
test('partial-list ranges separate held storage, scheduled work and address hypotheses',()=>{
  const sample='partial.4[held.14@0xffff80002754d000+0x2000|RootSrv.14@0xffff80002754e000+0x4|kept@0x80002754d000+0x1000|scratch@0x80002754e004+0x40]'
  const line=ranged.replace(' list_resources',' host_list_id=230 list_resources')
    .replace(', commands',' va_map='+sample+', commands')
  const read=(s,...prefix)=>parse(...prefix,s).bufferSample
  const v=read(line,b580)
  assert.equal(v.status,'partial')
  assert.equal(v.entries,4)
  assert.equal(v.raw.matches.length,0)
  assert.equal(v.raw.nearest.distanceBytes,'1')
  assert.deepEqual(v.coveringResources,[])
  const scratch=line.replace('scratch@0x80002754e004+0x40','scratch@0xffff80002754d000+0x100c')
  assert.deepEqual(read(scratch,b580).coveringResources,[{
    kind:'scratch',start:'0xffff80002754d000',bytes:'0x100c',offset:'4096'
  }])
  assert.deepEqual(read(scratch.replace('+0x100c','+0x100b'),b580).coveringResources,[])
  assert.equal(read(scratch.replace('next unconfirmed op 5','next unconfirmed op 6'),b580).coveringResources,undefined)
  assert.deepEqual(v.hypothesis48.matches.map(x=>[x.scope,x.kind,x.shadow]),
    [['logicalShadow','held','14'],['scheduled','RootSrv','14']])
  assert.equal(read(line).hypothesis48,undefined)
  assert.equal(read(line.replace('host_list_id=230','')),undefined)
  assert.equal(read(line.replace('matched=Some(0)','matched=None')),undefined)
  assert.equal(read(line.replace(sample,'busy')).status,'busy')
  for (const x of ['sample.1[]','partial.1[kept@0xffffffffffffffff+0x1]','sample.2[kept@0x1+0x1','sample.1[upload@0x1+0x0]'])
    assert.equal(read(line.replace(sample,x)).status,'malformed')
})
test('mesh-only indirect markers require an exact command and carry no inferred pixel stage',()=>{
  const single='indirect [mesh 656fdcac1e85f2ea] kind=10 max=2 stride=16'
  const line=indirect.replaceAll(mesh,single+' mesh_args=0xffff80002754e000+0x1c counted=true')
  const r=parse(b580,line)
  const span={start:'0xffff80002754e000',bytes:'0x1c',counted:true,
    raw:'outside maximum span',hypothesis48:'within maximum span'}
  const expected={mesh:'656fdcac1e85f2ea',max:2,stride:16,argumentSpan:span}
  assert.deepEqual(r.nextUnconfirmedMeshIndirect,expected)
  assert.deepEqual(r.recordedMeshWindow,[{position:178,...expected}])
  for(const invalid of ['656fdcac1e85f2e','656fdcac1e85f2ea, pixel','656fdcac1e85f2ea, pixel a']){
    const rejected=parse(b580,line.replaceAll('656fdcac1e85f2ea',invalid))
    assert.equal(rejected.nextUnconfirmedMeshIndirect,undefined)
    assert.equal(rejected.recordedMeshWindow,undefined)
  }
  for(const bad of [line.replaceAll('+0x1c','+0x20'),line.replaceAll('stride=16','stride=14'),
    line.replaceAll('max=2','max=0'),line.replace(single,mesh),line.replaceAll('matched=Some(0)','matched=None')])
    assert.equal(parse(b580,bad).nextUnconfirmedMeshIndirect,undefined)
})
test('adjacent 12-byte mesh arguments do not cover the padding or identify the next shader',()=>{
  const gap=ranged.replace('at 0x80002754e000','at 0x80002754e010')+
    '; command 180 (op 5): '+mesh.replace('f710','f711')+' mesh_args=0xffff80002754e020+0xc counted=false'
  const r=parse(b580,gap)
  assert.deepEqual(r.recordedMeshWindow.map(x=>x.position),[178,180])
  assert.ok(r.recordedMeshWindow.every(x=>x.argumentSpan.hypothesis48==='outside maximum span'))
  assert.equal(r.nextUnconfirmedMeshIndirect.pixel,'f710ed8f1038035e')
  assert.equal(parse(b580,gap.replace('matched=Some(0)','matched=None')).recordedMeshWindow,undefined)
  assert.equal(parse(b580,gap.replace('command 180','command 178')).recordedMeshWindow,undefined)
})
test('a recorded ExecuteIndirect is a boundary only, and older runs have no argument range',()=>{
  const a=parse(b580,indirect)
  assert.deepEqual(a.nextUnconfirmedMeshIndirect,{mesh:'9f1f95875944d82a',pixel:'f710ed8f1038035e',max:1,stride:12})
  for (const wrong of [indirect.replace('op 5 [','op 3 ['),indirect.replace('max=1','max=2'),
    indirect.replaceAll('kind=10','kind=2'),indirect.replace('matched=Some(0)','matched=None'),
    ranged.replaceAll('+0xc','+0x30'),ranged.replaceAll('0xffff80002754e000','0xfffffffffffffffc')])
    assert.equal(parse(b580,wrong).nextUnconfirmedMeshIndirect,undefined)
})
test('B580 VA hypothesis remains distinct from the driver address and respects half-open bounds',()=>{
  const a=parse(b580,ranged)
  assert.deepEqual(a.faultAddress,{raw:'0x80002754e000',hypothesis48:'0xffff80002754e000'})
  assert.deepEqual(a.nextUnconfirmedMeshIndirect.argumentSpan,{start:'0xffff80002754e000',bytes:'0xc',
    counted:false,raw:'outside maximum span',hypothesis48:'within maximum span'})
  const b=parse(b580,ranged.replace('0x80002754e000','0x80002754e00c'))
  assert.equal(b.nextUnconfirmedMeshIndirect.argumentSpan.hypothesis48,'outside maximum span')
  for(const lines of [[ranged],[b580.replace('57867','1'),ranged],
    [b580,ranged.replace('0x80002754e000','0xffff80002754e000')],[b580,ranged.replace('0x80002754e000','0x70002754e000')]])
    assert.equal(parse(...lines).faultAddress.hypothesis48,undefined)
})

test('legacy HUNG-02 associates an exact flight and excludes empty lists',()=>{
  const r=parse(landing,header+'["89/89 None", "89/198 Some(0)", "0/1 None"]'+legacy+'; a list stopped at command 0 of 1 (op 6)')
  assert.deepEqual([r.done,r.length,r.op,r.marker],[89,198,6,'no marker'])
  assert.deepEqual(r.computeBindings,['cafe1234'])
  assert.deepEqual(r.sequence,[5,6])
  assert.equal(r.origin.slot,21)
  assert.equal(r.nextUnconfirmedDispatch,undefined)
})
test('fingerprint is exclusive to the matched recording, with no shader attribution',()=>{
  const a='[compute 9146291b38ea9ce1]', b='[mesh 9f1f95875944d82a, pixel f710ed8f1038035e]'
  const log=landing.replace('["[compute cafe1234]"]',JSON.stringify([a,b]))
  const record=header+'["89/198 Some(0)"]'+legacy+'; a list stopped at command 0 of 2 (op 5), its pipelines ["[compute deadbeefdeadbeef]"]'
  const r=parse(log,record)
  assert.deepEqual(r.recordedPipelineContext.labels,[a,b])
  assert.equal(r.nextUnconfirmedDispatch,undefined)
  assert.equal(r.nextUnconfirmedMeshIndirect,undefined)
  assert.notEqual(parse(log.replace('f710','f711'),record).recordedPipelineContext.labelsSha256,r.recordedPipelineContext.labelsSha256)
  assert.equal(parse(log.slice(0,-1),record).recordedPipelineContext,undefined)
  assert.equal(parse(log,marked.replace('slot=21','slot=20')).recordedPipelineContext,undefined)
})
test('shifted marker position preserves queue, resources and target fence without rounding',()=>{
  const r=parse(marked.replace('4223','9007199254740993'))
  assert.deepEqual([r.done,r.withoutSetMarker,r.op,r.origin.queue,r.origin.targetFence],[178,89,6,'graphics','9007199254740993'])
  assert.deepEqual(r.resources,{textures:1,kept:2,shadows:3,uploadBytes:1024})
  assert.deepEqual(r.nextUnconfirmedDispatch,{shader:'cafe1234',groups:'3x4x5'})
})
test('no inference from a nearby label, marker operation, conflicting origin or absent association',()=>{
  assert.equal(parse(marked.replace('command 178 (op','command 179 (op')).nextUnconfirmedDispatch,undefined)
  assert.equal(parse(marked.replaceAll('op 6','op 0')).nextUnconfirmedDispatch,undefined)
  assert.equal(parse(marked.replace('Some(0)','Some(4)')).nextUnconfirmedDispatch,undefined)
  assert.equal(parse(marked.replace('SetMarker=89','SetMarker=189')).nextUnconfirmedDispatch,undefined)
  assert.equal(parse(landing,marked.replace('slot=21','slot=20')).computeBindings,undefined)
  assert.equal(parse(landing,marked.replace('matched=Some(0)','matched=None')).nextUnconfirmedDispatch,undefined)
  assert.equal(parse(landing,header+'["89/198 Some(0)", "89/198 None"]'+legacy).origin,undefined)
  assert.equal(parse(landing,header.replace('of 1 lists','of 3 lists')+'["89/198 Some(0)"]'+legacy).origin,undefined)
})
test('multiple partial lists stay separate even with a zero-progress list between them',()=>{
  const r=parse(marked+'; a list stopped at command 0 of 7 (op 6)'+legacy)
  assert.equal(r.done,undefined)
  assert.deepEqual(r.partialLists.map(x=>x.done),[178,89])
  assert.equal(r.partialLists[1].resources,undefined)
})
test('prelude, memory samples and CPU pipeline creation cannot leak to a different session',()=>{
  const ram='[stderr] 2026-12-12T14:48:40.155698Z INFO avail_commit_mb=559 avail_phys_mb=8938'
  const dxgi=error+'DXGI process memory after device removal local_usage_bytes=8084725760 local_budget_bytes=10673192960 shared_usage_bytes=575668224 shared_budget_bytes=16329570304'
  const cpu=error+'device removal: the submitting thread was between submissions (12 submissions started and not finished), of 0 lists, for 6210.1 ms; pipelines: no creation running; objects'
  const pre=error+'DRED before submission prelude (no list association); breadcrumbs (done/count, list) ["89/198 None"]'+legacy
  const rows=collectIncidents([landing,build,ram,pre,cpu,dxgi,fatal,'[stderr] larp: 0x887A0006',build,fatal].join('\n'))
  assert.equal(rows.length,2)
  const [a,b]=rows
  assert.deepEqual([a.commitMiB,a.physMiB,a.afterRemoval.localBytes],[559,8938,8084725760])
  assert.notEqual(a.sampleUtc,a.afterRemoval.utc)
  assert.deepEqual([a.submitter.outstanding,a.submitter.cpuCreation,a.origin],[12,false,undefined])
  assert.deepEqual([b.done,b.afterRemoval,b.commitMiB,b.submitter],[undefined,undefined,undefined,undefined])
})

test('dropped signatures and hitch timings stay on the CPU side of the report',()=>{
  const warn=error.replace('ERROR','WARN')
  const skip=warn.replace('gpu::host','gpu::list')+'indirect execution: dropped (said once per signature) stride=16 args=[[0, 99, 8, 0]] max=1'
  const hitch=warn+'hitch: frame interval exceeded threshold dt_ms=2709.3 thin_wait_ms=2473.4 pso_wait_ms=729.3 draws=12122 making=40'
  const r=parse(skip,hitch)
  assert.equal(r.indirectWarnings[0].stride,16)
  assert.equal(r.indirectWarnings[0].kind,0)
  assert.equal(r.lastHitch.dt_ms,2709.3)
  assert.equal(r.lastHitch.pso_wait_ms,729.3)
  assert.equal(r.origin,undefined)
  assert.equal(r.op,undefined)
  assert.equal(parse(skip,hitch,build).lastHitch,undefined)
})

test('distinguish Intel context success from a module name or just a preset',()=>{
  const dlss='[stdout] dlss           XeSS: XeSS 2.0.2'
  const config='[stdout] settings  upscaler=xess, upscaler_mode=performance, ray_reconstruction=off, reflex=off'
  assert.equal(parse(dlss,config).xessInitUtc,undefined)
  assert.equal(parse(dlss,config).ngxMissing,undefined)
  const result=parse(config,'[stdout] dlss  DLSS not there: no NGX core',error+'XeSS: the title preset="balanced"',error+'XeSS: context initialised flags=0x102 result=0, success')
  assert.equal(result.ngxMissing,true)
  assert.equal(result.requested.upscaler_mode,'performance')
  assert.equal(result.xessPreset,'balanced')
  assert.ok(result.xessInitUtc)
})

test('join drops by exact recording ID only and keep the real breadcrumb',()=>{
  const warn=error.replace('ERROR','WARN').replace('gpu::host','gpu::list')
  const skip=warn+'indirect execution: dropped (once per signature and cause) stride=16 args=[[0, 99, 8, 0]] max=1 counted=false reason=PipelinePending host_list=Some(9007199254740993)'
  const stop=marked.replace('slot=21','slot=21 host_list_id=9007199254740993')
  const r=parse(skip.replace('993)','992)'),skip,stop)
  assert.deepEqual(r.warningIndicesOnSameList,[1])
  assert.equal(r.indirectWarnings[1].reason,'PipelinePending')
  assert.equal(r.nextUnconfirmedDispatch.shader,'cafe1234')
  assert.equal(parse(skip,marked).warningIndicesOnSameList,undefined)
  assert.equal(parse(skip,build,stop).warningIndicesOnSameList,undefined)
})

test('drained banner, host wait and first removal stay independent of the terminal COPY error',()=>{
  const make=error.replace('ERROR','INFO').replace('gpu::host','gpu::pipeline::make')
  const r=parse(make+"pipelines: the title's render phases are built, it was held until every queued pipeline was made queued_at_its_start=3 ms=58",
    make+'pipelines: banner hidden after queue drained last_made=10 last_total=13 batch_finished=13 waiting=0',
    error.replace('host','heaps')+'buffer HRESULT(0x887A0005)',error+'buffer 0x887A0005',
    error+'system headroom after device removal commit_bytes=1000 physical_bytes=9000',
    error+'DRED at device removal; flight line unavailable; breadcrumbs (done/count, list) []',
    error+'no list for the copy queue; device removed: HUNG (0x887A0006)')
  assert.equal(r.renderReady.waitMs,58)
  assert.equal(r.lastBannerDrained.lastRequested,10)
  assert.equal(r.firstRemoved.module,'heaps')
  assert.equal(r.failureSite,'copyQueueList')
  assert.equal(r.fallbackDred.flightLineAvailable,false)
  assert.equal(r.fallbackDred.hasBreadcrumbNodes,false)
  assert.equal(r.postRemovalHeadroom.commitBytes,1000)
  assert.equal(r.nextUnconfirmedDispatch,undefined)
})

test('adjacent recorded indirect commands do not become the unconfirmed dispatch',()=>{
  const row=parse(marked.replace(header,error+'DRED at device removal; breadcrumbs (done/count, list) ')+
    '; command 180 (op 5): indirect [compute abcdef] kind=2 max=1 stride=12')
  assert.equal(row.recordedComputeWindow[1].shader,'abcdef')
  assert.equal(row.nextUnconfirmedDispatch.shader,'cafe1234')
  assert.equal(row.fallbackDred.hasBreadcrumbNodes,true)
})
test('an empty TLAS request is distinct from a loaded RT scene',()=>{
  const line=error.replace('::host','::rt')+'host ray tracing: LARP_RT=off, rays trace against an empty TLAS'
  const r=parse(line)
  assert.equal(r.emptyTlasRequested,true)
  assert.equal(r.hostRt,undefined)
  assert.equal(parse(line,build).emptyTlasRequested,undefined)
})

test('associate same-run compute selection with recorded commands, never claim execution',()=>{
  const id='3592426e3e9142d8'
  const digest='68c1d15bba81473e'
  const entry=error.replace('ERROR','INFO').replace('gpu::host','gpu::shader_replace')+
    'shader replaced hash="'+id+'" stage="compute" file=test size=49188 blake3='+digest+' digest="kept"'
  const row=(...previous)=>parse(...previous,marked.replaceAll('cafe1234',id)).recordedComputeWindow[0]
  assert.deepEqual(row(entry).replacementSelected,{blake3Prefix:digest,bytes:49188})
  assert.equal(row(entry,build).replacementSelected,undefined)
  assert.equal(row(entry.replace('stage="compute"','stage="pixel"')).replacementSelected,undefined)
  assert.equal(row(entry,entry.replace(digest,'f'.repeat(16))).replacementSelected.conflicting,true)
})
