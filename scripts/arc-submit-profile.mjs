// SPDX-License-Identifier: GPL-3.0-or-later
// Compare complete submission summaries strictly within the RGB window.
// Dispatch elapsed time may include queue and worker waits. Never add timings.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
export function profile(log){
  const lines=log.split('\n')
  const time=line=>Date.parse(line.split(' ')[0])
  const rgb=lines.filter(l=>l.includes('Arc RGB order stage="input"'))
  const start=time(rgb[0]??''),end=time(rgb.at(-1)??'')
  if(!(end>start))throw Error('janela de RGB ausente')
  let prev=NaN,frames=0,batches=0,slow=0,blocked=0,translated=0,largest=0,summaryCount=0
  const av={lists:0,takeMs:0,presentWaitMs:0,fenceWaitMs:0,submitElapsedMs:0}
  const tail={batches:0,waits:0,timeouts:0,completions:0,postPublishUs:0,maxPostUs:0,workerMask:0n}
  for(const l of lines){
    if(l.includes('submit ahead (LARP_SUBMIT_AHEAD), a frame over')){
      const t=time(l),inside=prev>=start&&t<=end&&t>prev
      prev=t
      if(!inside)continue
      const m=l.match(/over (\d+) frames: .*?\(([\d.]+) lists\).*?threads ([\d.]+) ms taking the lists, ([\d.]+) ms waiting at present .*?, ([\d.]+) at a fence .*?on larp-submit-ahead ([\d.]+) ms running them/)
      if(!m)throw Error('formato de submissão diferente')
      const [n,...values]=m.slice(1).map(Number)
      if(!n||!values.every(Number.isFinite))throw Error('janela inválida')
      summaryCount++;frames+=n
      Object.keys(av).forEach((k,i)=>av[k]+=values[i]*n)
    }else if(l.includes('Arc: slow list batch on submitting thread')&&time(l)>=start&&time(l)<end){
      const m=l.match(/total_us=(\d+) translate_us=(\d+) condvar_us=(\d+) other_us=(\d+)/)
      if(!m)throw Error('formato de lote diferente')
      const [n,tr,cv,rest]=m.slice(1).map(Number)
      if(n<8000||tr+cv+rest!==n)throw Error('divisão do lote inválida')
      batches++;slow+=n;blocked+=cv;translated+=tr;largest=Math.max(largest,n)
      if(l.includes('post_publish_us=')||l.includes('timeouts=')){
        const t=l.match(/waits=(\d+) lists=\d+ timeouts=(\d+) completions=(\d+) post_publish_us=(\d+) max_post_us=(\d+) worker_mask=(\d+)/)
        if(!t)throw Error('registro de publicação truncado')
        const [waits,timeouts,completions,post,peak]=t.slice(1,6).map(Number)
        if(timeouts>waits||completions>waits||peak>post||post>cv||(!completions&&post))throw Error('publicação inconsistente')
        tail.batches++;tail.waits+=waits;tail.timeouts+=timeouts;tail.completions+=completions
        tail.postPublishUs+=post;tail.maxPostUs=Math.max(tail.maxPostUs,peak)
        tail.workerMask|=BigInt(t[6])
      }
    }
  }
  if(!frames)throw Error('sem intervalos completos')
  if(tail.batches&&tail.batches!==batches)throw Error('instrumentação mista')
  for(const k of Object.keys(av))av[k]=+(av[k]/frames).toFixed(3)
  return {sha256:createHash('sha256').update(log).digest('hex'),start,end,frames,summaryCount,...av,
    slowTail:tail.batches?{...tail,workerMask:'0x'+tail.workerMask.toString(16),
      pctOfWait:blocked?+(100*tail.postPublishUs/blocked).toFixed(3):null}:null,
    slowBatches:batches,peakSlowMs:largest/1000,slowCondvarPct:slow?+(100*blocked/slow).toFixed(2):null,
    slowTranslatePct:slow?+(100*translated/slow).toFixed(2):null}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
 const [src,dst]=process.argv.slice(2)
 const r=profile(fs.readFileSync(src,'utf8'))
 fs.writeFileSync(dst,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
 console.log(r)
}
