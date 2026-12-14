import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { correlate, compareProbe } from '../../scripts/arc-session.mjs'

function fixture() {
  const source = readFileSync(new URL('../../crates/larp-gpu/src/arc_bench.rs',import.meta.url),'utf8')
  const lines = [source.match(/"(frame,interval_us,draws,[^"]+)"/)[1]]
  const dxgi = [source.match(/"(elapsed_us,local_budget_bytes,[^"]+)"/)[1]]
  const os = ['utc_ms,elapsed_ms,pid,adapter,cpu_total_pct,gpu_temp_c,process_dedicated_bytes']
  for (let i=0;i<3000;i++) lines.push([i+1,40000,77,0,0,0,0,0,0,0,0,0,0].join(','))
  for (let i=0;i<120;i++) dxgi.push([i*1e6,400,i===20?450:350,1000,100,1920,1080,i?1280:'',i?720:''].join(','))
  for (let i=0;i<140;i++) os.push([100000+i*1000,1000+i*1000,42,'luid_0x00000000_0x00010316_phys_0',25,50,''].join(','))
  const txt = 'api=D3D12\nframe_generation=off\nsuccessful_present_intervals=3000\nframes=3000\nelapsed_us=120000000\n'
  return ['arc-229500-42.csv',lines.join('\n'),dxgi.join('\n'),txt,os.join('\n'),
      {target:'Core',pid:42,complete:true,exit_code:0,rows:140,requested_s:140,exe_sha256:'a'.repeat(64),collector_sha256:'b'.repeat(64)}]
}

test('selects matching window, reports budget overruns and preserves unavailable metrics',()=>{
  const r=correlate(...fixture())
  assert.equal(r.telemetry_samples,120)
  assert.equal(r.local_over_budget_samples,1)
  assert.equal(r.local_headroom_bytes.min,-50)
  assert.equal(r.os.process_dedicated_bytes,null)
  assert.deepEqual(r.xess_to_output,['unknown -> 1920x1080','1280x720 -> 1920x1080'])
  assert.equal(r.producer.rendered_frames_verified,null)
})
test('rejects launcher, wrong process, missing coverage, FG, clock jumps and changed adapter',()=>{
  for (const mutate of [
    a=>a[5].target='Launcher', a=>a[5].pid=43, a=>a[0]='arc-339500-42.csv',
    a=>a[3]=a[3].replace('off','on'), a=>a[4]=a[4].replace('113000,14000','113800,14000'),
    a=>a[4]=a[4].replace('10316','10317'), a=>a[5].complete=false,
    a=>a[2]=a[2].replace('\n0,','\n1,')
  ]) {
    const a=fixture()
    mutate(a)
    assert.throws(()=>correlate(...a))
  }
})

function withScene() {
  const a=fixture()
  a[3]+='scene_probe=5x32\n'
  const source=readFileSync(new URL('../../crates/larp-gpu/src/arc_bench/scene.rs',import.meta.url),'utf8')
  const header=source.match(/"(frame,title_present,readable,[^"]+)"/)[1]
  const samples=[header]
  for(let i=0;i<3000;i++){
    const repeated = i>=1 && i<=50
    const missing = i===51
    const regions = i===0 || missing || i===52 || i===99 ? '' : repeated ? 0 : 5
    samples.push([i+1,500+i+(i>=99?1:0),+!missing,regions,missing?'':+(i<=50),
      7,2,1,130,2,5,1000,500].join(','))
  }
  a.push(samples.join('\n'))
  return a
}

test('120 s scene sample separates gaps, zero change and black regions from producer cadence',()=>{
  const result=correlate(...withScene())
  assert.equal(result.producer.base_fps,25)
  assert.equal(result.producer.rendered_frames_verified,null)
  assert.equal(result.producer.displayed_frames_verified,null)
  const s=result.scene
  assert.deepEqual(s.coverage,{readable:2999,missing:1,discontinuities:1,comparable:2996,unpaired:4})
  assert.equal(s.longest_unchanged_ms,2000)
  assert.equal(s.longest_dark_ms,2000)
  assert.equal(s.all_dark_observations,51)
  assert.equal(s.unchanged_intervals,50)
  assert.equal(s.rgb_change_intervals,2946)
  assert.equal(s.worker_counters.shader_hits,6000)
  assert.equal(s.worker_counters_slowest_1pct.pso_load_us,15000)
})

test('rejects missing scene data and comparisons across gaps, accepts old intervals without a probe',()=>{
  assert.equal(correlate(...fixture()).scene,null)
  const a=withScene()
  assert.throws(()=>correlate(...a.slice(0,-1)),/cena/)
  for(const sample of [a[6].split('\n').slice(0,-1).join('\n'),
      a[6].replace('1,500,1,,1','1,500,1,5,1'),a[6].replace('53,552,1,,0','53,552,1,3,0'),
      a[6].replace('2,501,1,0,1','2,501,1,6,1'),a[6].replace('52,551,0,,,','52,551,0,0,1,')]){
    assert.notEqual(sample,a[6])
    assert.throws(()=>correlate(...a.slice(0,-1),sample),/cena/)
  }
})

test('pares A/B exigem mesma rota automática, telemetria, resolução e resolução temporal',()=>{
  const a=fixture(), b=withScene()
  a[3]+='scene_probe=off\n'
  for(const f of [a,b]) {
    f[2]=f[2].replace('1920,1080,,','1920,1080,1280,720')
    f[3]+='automatic_walk=true\n'
    const late=f[4].split('\n').slice(1).map(line=>line.replace(/^(\d+),(\d+)/,(_,utc,t)=>(+utc+140000)+','+(+t+140000)))
    f[4]+='\n'+late.join('\n')
    f[5].rows=f[5].requested_s=280
  }
  b[0]='arc-369500-42.csv'
  b[1]=b[1].replace('3000,40000,','3000,80000,')
  b[3]=b[3].replace('120000000','120040000')
  const base=correlate(...a), on=correlate(...b)
  const pair=compareProbe(on,base)
  assert.equal(pair.first,'off')
  assert.equal(pair.delta_mean_interval_ms,0.0133)
  assert.equal(pair.producer_delta.worst_ms,40)
  assert.equal(pair.os_mean_delta.process_dedicated_bytes,null)
  assert.equal(pair.gameplay_verified,null)
  assert.throws(()=>correlate(...a,b[6]),/cena/)
  for(const mismatch of [{probe:null},{pid:3},{automatic_walk:false},{exe_sha256:'f'.repeat(64)},
    {start_ms:on.start_ms,end_ms:on.end_ms},{xess_to_output:['unknown -> 1920x1080']},
    {xess_to_output:['800x600 -> 1920x1080']},{dxgi_max_gap_us:4000000}])
    assert.throws(()=>compareProbe({...base,...mismatch},on))
})
