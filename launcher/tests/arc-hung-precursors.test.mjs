// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {inspectFullHD} from '../../scripts/arc-hung-precursors.mjs'
const start='Akito X Arc build build="AKITO-X-ARC-BUILD-ID:qa;"\nthe title\'s output size this run: 1920x1080\nLARP_RT=off\n'
const line=(s,msg)=>'[stderr] 2026-12-14T04:02:0'+s+'.000001Z '+msg+'\n'
const alert='Arc: outstanding fence unchanged queue="direct" observed_ms=300 done=9007199254740993'
test('only pre-notice diagnostics count, including a reordered earlier event',()=>{
  const input=start+line(1,'Arc: headroom band level=1 commit_mib=4800 ram_mib=7000')+
    line(2,alert)+line(5,'0x887A0006')+line(4,'landing at the removal')+
    line(4,'Arc: fence advanced again queue="direct" observed_ms=500')+line(6,'Arc: headroom band level=2 commit_mib=500 ram_mib=7000')
  const [r]=inspectFullHD(input)
  assert.equal(r.hung,true)
  assert.equal(r.latestBeforeNoticeMs,2000)
  assert.equal(r.lastMemoryTransition.commitMiB,4800)
  assert.equal(r.excludedFromNotice,2)
  assert.equal(r.warningsWithoutObservedRecovery.direct.done,'9007199254740993')
  assert.equal(r.peakLoggedMs,null)
})
test('separate recovery, absent timestamps and session resets',()=>{
  const first=start+line(1,alert)+line(2,alert.replace('direct','compute'))+line(3,'Arc: fence advanced again queue="direct"')
  const [a,b]=inspectFullHD(first+start+line(4,'hitch: frame interval exceeded threshold dt_ms=400.1')+'[launcher] 0x887A0006')
  assert.deepEqual(Object.keys(a.warningsWithoutObservedRecovery),['compute'])
  assert.equal(a.recoveries,1)
  assert.equal(a.hung,false)
  assert.equal(b.hung,true)
  assert.equal(b.monitored,false)
  assert.equal(b.warningCount,null)
  assert.equal(b.firstNoticeUtc,null)
  assert.equal(b.peakLoggedMs,400.1)
})
test('exclude unconfirmed settings and mixed output sizes',()=>{
  assert.deepEqual(inspectFullHD(start.replace('LARP_RT=off','')+start.replace('1920x1080','other')+start+'the title\'s output size this run: 1280x720'),[])
})
