// SPDX-License-Identifier: GPL-3.0-or-later
// Independent, relative timing for the cohort of producer Presents. Never
// infer a UTC display window from the producer clock or count unique pixels.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
const check=(c,msg)=>{if(!c)throw Error(msg)}
const numeric=s=>/^\d+(\.\d+)?$/.test(s)&&Number.isFinite(+s)
const round=n=>+n.toFixed(4)
const hash=s=>createHash('sha256').update(s).digest('hex')
const stats=a=>{
  const sorted=a.slice().sort((x,y)=>x-y)
  const p=q=>round(sorted[Math.ceil(q*sorted.length)-1])
  const mean=x=>x.reduce((s,v)=>s+v,0)/x.length
  return {n:a.length,mean:round(mean(a)),p50:p(.5),p95:p(.95),p99:p(.99),max:p(1),
    over33:a.filter(v=>v>1000/30).length}
}
export function cohort(pm,base,pid) {
  const lines=pm.trim().split(/\r?\n/),raw=base.trim().split(/\r?\n/)
  check(lines.shift()==='# pid,'+pid && Number.isSafeInteger(pid)&&pid>0,'pid')
  const anchor=(s,key)=>{
    const [name,...k]=s.split(',')
    check(name==='# '+key&&k.length===4&&k.every(v=>/^\d+$/.test(v)),'anchor')
    const [a,b,epoch,hz]=k.map(BigInt)
    check(hz>0n&&b>=a&&(b-a)*1000n<=hz,'QPC')
    return {q:(a+b)/2n,hz,epoch}
  }
  const a=anchor(lines.shift(),'begin'),b=anchor(lines.pop(),'end')
  check(a.hz===b.hz&&b.q>a.q,'frequency')
  const ms=q=>Number(q-a.q)*1000/Number(a.hz)
  check(lines.shift()==='chain,qpc,frame_type,display_ms,until_display_ms,gpu_busy_ms,between_ms,dropped','pm header')
  check(raw.shift()==='frame,interval_us,draws,present_us,fg_us,prep_us,pre_prep_us,gpu_wait_us,worker_wait_us,reflex_us,pacer_us,heapfeed_us,pso_wait_us','producer header')
  const dt=raw.map((s,i)=>{
    const f=s.split(',')
    check(f.length===13&&f.every(numeric)&&+f[0]===i+1&&+f[1]>0&&+f[4]===0,'invalid producer or FG')
    return +f[1]/1000
  })
  const span=dt.reduce((s,x)=>s+x,0)
  check(span>=120000&&span-dt.at(-1)<120000&&dt.length>=1000,'incomplete capture')
  const rows=lines.map(s=>{
    const [chain,q,kind,dur,lat,busy,gap,drop,...rest]=s.split(',')
    check(!rest.length&&/^[1-9]\d*$/.test(chain)&&/^\d+$/.test(q)&&/^[01]$/.test(drop)&&
      [gap,dur,lat,busy].every(v=>v?.length)&&numeric(gap)&&/^[012]$/.test(kind),'event')
    check(BigInt(q)>=a.q&&BigInt(q)<=b.q,'event outside QPC anchors')
    return {chain,t:ms(BigInt(q)),dur:+dur,lat:+lat,busy:+busy,gap:+gap,drop:+drop,kind:+kind}
  })
  check(rows.length<=50000&&new Set(rows.map(r=>r.chain)).size===1,'ambiguous session')
  // Accept only one contiguous match, including a margin against competing
  // sequences. Stay in QPC throughout. No missing events or clock warping.
  let best=Infinity,runner=Infinity,index=-1
  for(let i=1;i+dt.length<rows.length;i++){
    let sum=0
    for(let j=0;j<dt.length;j++)sum+=Math.abs(dt[j]-rows[i+j].gap)
    const mae=sum/dt.length
    if(mae<best){runner=best;best=mae;index=i}
    else runner=Math.min(runner,mae)
  }
  check(best<.5&&runner>best+1&&Number.isFinite(runner),'weak or ambiguous match')
  let drift=0,maxDrift=0,prev=null,skew=0
  const selected=rows.slice(index,index+dt.length)
  const shown=[]
  for(let j=0;j<=dt.length;j++){
    const r=rows[index+j],delta=r.t-rows[index+j-1].t
    check(delta>0&&Math.abs(delta-r.gap)<.1,'present gap')
    if(j<dt.length){
      drift+=r.gap-dt[j]
      maxDrift=Math.max(maxDrift,Math.abs(drift))
      check(maxDrift<5,'drift')
    }
    if(r.drop){check(j<dt.length,'incomplete final hold');continue}
    const at=r.t+r.lat
    check(r.dur>0&&r.lat>=0&&Number.isFinite(at+r.dur),'display timing')
    if(prev){
      skew=Math.max(skew,Math.abs(at-prev.at-prev.dur))
      check(at>prev.at&&skew<.25,'display order')
    }
    prev={at,dur:r.dur}
    if(j<dt.length)shown.push(r.dur)
  }
  check(shown.length>0,'no display')
  const busy=selected.map(r=>r.busy).filter(x=>Number.isFinite(x)&&x>=0)
  const rate=x=>round(x.length*1000/x.reduce((s,v)=>s+v,0))
  return {pmHash:hash(pm),baseHash:hash(base),pid,utcSkewMs:round(Number(b.epoch-a.epoch)/1e4-ms(b.q)),
    index,maeMs:round(best),runnerMs:round(runner),maxDriftMs:round(maxDrift),displayErrorMs:round(skew),
    producerMs:stats(dt),producerFPS:rate(dt),shown:shown.length,dropped:dt.length-shown.length,
    unclassified:selected.filter(r=>!r.drop&&r.kind!==2).length,displayHoldMs:stats(shown),
    rateByHolds:rate(shown),low1ByHolds:rate(shown.slice().sort((a,b)=>b-a).slice(0,Math.ceil(shown.length/100))),
    gpuBusyMs:busy.length?stats(busy):null,
    note:'Coorte identificada por intervalos monotônicos. Sem janela UTC, prova de imagem única ou latência física.'}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [pm,base,pid,out]=process.argv.slice(2)
  const r=cohort(fs.readFileSync(pm,'utf8'),fs.readFileSync(base,'utf8'),+pid)
  fs.writeFileSync(out,JSON.stringify(r,null,2)+'\n',{flag:'wx'})
  console.log(r)
}
