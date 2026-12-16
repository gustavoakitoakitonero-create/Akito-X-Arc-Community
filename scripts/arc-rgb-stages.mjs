// SPDX-License-Identifier: GPL-3.0-or-later
// Each stage is compared only to itself. Pair links a single XeSS call.
// "clock" at recording time is NOT a join key for scene or scanout.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
const stages=['input','output','scene','before']
const empty=fn=>Object.fromEntries(stages.map(k=>[k,fn()]))
const check=(ok,why)=>{if(!ok)throw Error(why)}
function parse(line,upper){
  const v=Object.fromEntries([...line.matchAll(/\b(\w+)="?(\w+)/g)].map(m=>m.slice(1)))
  const bands=upper?1:3
  check(stages.includes(v.stage)&&v.rgb?.length===288*bands&&/^[a-f0-9]+$/i.test(v.rgb),'bad RGB record')
  for(const k of ['clock','pair','width','height','format','bad','black','green','short']){
    check(/^\d+$/.test(v[k])&&Number.isSafeInteger(+v[k]),'bad '+k)
    v[k]=+v[k]
  }
  check(v.width>=24&&v.height>0&&v.clock>0&&(v.stage==='scene')===(v.pair===0)
    &&v.black+v.green+v.bad<=bands*v.width&&v.short<=v.width,'bad sample')
  if(upper)check(v.stage!=='scene'&&v.y===String(Math.floor(v.height/16)),'bad upper row')
  v.id=v.pair||v.clock
  v.layout=[v.width,v.height,v.format].join('/')
  v.tiles=v.rgb.match(/.{12}/g).map(s=>s.match(/.{4}/g).map(h=>parseInt(h,16)))
  return v
}
function signals(a,b,c){
  if(!a||!b||!c||a.layout!==b.layout||c.layout!==b.layout||a.bad||b.bad||c.bad)return
  // Late diagnostic windows have contiguous pair IDs even across long gaps.
  if(b.clock<a.clock||c.clock<b.clock||b.clock-a.clock>1||c.clock-b.clock>1)return
  const dark=[],green=[],tint=[],brightGreen=[]
  b.tiles.forEach(([r,g,u],i)=>{
    const x=a.tiles[i],z=c.tiles[i],min=Math.min(Math.max(...x),Math.max(...z))
    // A bright sky may change exposure or saturate between adjacent samples.
    // Flag a transient switch of dominant channel independently of luminance.
    // This is a candidate for visual review, separate from the dim-green test.
    const blueOrWhite=([r,g,b])=>b>=4096&&b>=r&&b>=g
    if(g>1536&&10*g>11*Math.max(r,u)&&blueOrWhite(x)&&blueOrWhite(z))
      brightGreen.push(i)
    if(x.some((v,j)=>Math.abs(v-z[j])>Math.max(100,min*.2)))return
    if(min>=240&&Math.max(r,g,u)<=min*.35)dark.push(i)
    const excess=([r,g,b])=>g-2*Math.max(r,b)
    // Also detect a change of hue across a dim FP16 band even if the
    // mean of each cell falls below the per-pixel green threshold.
    if(g>=96&&g<=1536&&g>=4*Math.max(r,u)&&x[0]>x[1]&&z[0]>z[1])tint.push(i)
    if(g>=160&&g<=1536&&g>2*Math.max(r,u)+96&&
       excess([r,g,u])-Math.max(excess(x),excess(z))>128)green.push(i)
  })
  const exceeds=(key,n)=>b[key]-Math.max(a[key],c[key])>=n
  return {dark,green,tint,brightGreen,greenSpike:exceeds('green',Math.max(6,b.width*.02)),shortSpike:exceeds('short',4)}
}
const cluster=xs=>xs.some((x,i)=>x%24<21&&xs[i+3]===x+3)
function readOrder(line){
  const v=Object.fromEntries([...line.matchAll(/\b(\w+)="?([\w()]+)/g)].map(m=>m.slice(1)))
  check(['input','output','before'].includes(v.stage),'order stage')
  for(const k of ['pair','clock','list','prefix','recorded']){
    check(/^\d+$/.test(v[k])&&Number.isSafeInteger(+v[k]),'bad order '+k)
    v[k]=+v[k]
  }
  check(v.pair>0&&v.clock>0&&/^(None|Some\(\d+\))$/.test(v.submitted),'bad submission')
  v.submitted=v.submitted==='None'?null:+v.submitted.slice(5,-1)
  return v
}
function orderSummary(map,records){
  const s={calls:0,ambiguous:0,unresolved:0,withRead:0,transitions:{}}
  for(const [pair,v] of map){
    if(!v){s.ambiguous++;continue}
    s.calls++
    if(v.submitted===null)s.unresolved++
    if(records.get(pair)?.clock===v.clock)s.withRead++
    const k=v.recorded+'->'+v.submitted
    s.transitions[k]=(s.transitions[k]??0)+1
  }
  return s
}
export function analyze(log,band='rows'){
  check(band==='rows'||band==='upper','unknown band')
  const upper=band==='upper'
  const records=empty(()=>new Map()),duplicates=empty(()=>0)
  const order={input:new Map(),output:new Map(),before:new Map()}
  for(const line of log.split('\n')){
    if(line.includes('Arc RGB order')){
      const o=readOrder(line.replace(/\x1b\[[\d;]*m/g,''))
      const m=order[o.stage]
      m.set(o.pair,m.has(o.pair)?null:o)
      continue
    }
    if(!line.includes('Arc RGB '+band+' '))continue
    const v=parse(line.replace(/\x1b\[[\d;]*m/g,''),upper)
    const map=records[v.stage]
    if(map.has(v.id)){duplicates[v.stage]++;map.set(v.id,null)}
    else map.set(v.id,v)
  }
  const pulses=empty(()=>new Map()),summary={},events=[]
  for(const stage of stages){
    const map=records[stage],p=pulses[stage]
    const s=summary[stage]={samples:0,duplicates:duplicates[stage],layouts:{},bad:0,maxGreen:0,maxShort:0,
      compared:0,dark:0,green:0,tint:0,brightGreen:0,short:0}
    for(const [id,v] of map){
      if(!v)continue
      s.samples++;s.layouts[v.layout]=(s.layouts[v.layout]??0)+1;s.bad+=v.bad
      s.maxGreen=Math.max(s.maxGreen,v.green);s.maxShort=Math.max(s.maxShort,v.short)
      const q=signals(map.get(id-1),v,map.get(id+1))
      if(!q)continue
      s.compared++;p.set(id,q)
      const dark=cluster(q.dark),green=cluster(q.green)||q.greenSpike||cluster(q.tint)
      if(cluster(q.tint))s.tint++
      const bright=cluster(q.brightGreen)
      if(bright)s.brightGreen++
      if(dark)s.dark++
      if(green)s.green++
      if(q.shortSpike)s.short++
      if(dark||green||bright||q.shortSpike)events.push({stage,id,clock:v.clock,black:v.black,greenPixels:v.green,
        runs:v.short,...q})
    }
  }
  check(stages.some(s=>summary[s].samples),'no usable samples')
  let pairs=0,compared=0,sharedDark=0,outputOnlyDark=0
  for(const [id,b] of records.output){
    const a=records.input.get(id)
    if(!a||!b||a.clock!==b.clock)continue
    pairs++
    const x=pulses.input.get(id),y=pulses.output.get(id)
    if(!x||!y)continue
    compared++
    if(cluster(y.dark)){
      if(cluster(y.dark.filter(i=>x.dark.includes(i))))sharedDark++
      if(!x.dark.length)outputOnlyDark++
    }
  }
  // Near in time and space is a lead only. Clock may repeat and the
  // pre-overlay surface is not proof of display. No identity join here.
  for(const e of events){
    if(e.stage==='scene')continue
    const binding=order[e.stage].get(e.id)
    if(binding?.clock===e.clock)e.binding=binding
    e.near=[]
    for(let title=e.clock-2;title<=e.clock+2;title++){
      const q=pulses.scene.get(title)
      if(!q)continue
      const overlap=(a,b)=>a.filter(k=>b.includes(k))
      const dark=overlap(e.dark,q.dark)
      const green=overlap([...new Set([...e.tint,...e.green])],[...q.tint,...q.green])
      if(cluster(dark)||cluster(green)||(e.greenSpike&&q.greenSpike))e.near.push({title,dark,green})
    }
  }
  const orders={input:orderSummary(order.input,records.input),output:orderSummary(order.output,records.output)}
  const bracket={paired:0,changed:0,greenBefore:0,greenAfter:0,greenBoth:0,examples:[]}
  if(order.before.size)orders.before=orderSummary(order.before,records.before)
  for(const [id,a] of records.before){
    const b=records.input.get(id),x=order.before.get(id),y=order.input.get(id)
    if(!a||!b||a.bad||b.bad||a.layout!==b.layout||a.clock!==b.clock||
      !x||!y||x.clock!==a.clock||y.clock!==a.clock||x.list!==y.list||x.prefix>y.prefix||
      x.submitted===null||x.submitted!==y.submitted)continue
    bracket.paired++
    const changed=a.rgb!==b.rgb||a.green!==b.green||a.black!==b.black||a.short!==b.short
    if(changed)bracket.changed++
    const p=pulses.before.get(id),q=pulses.input.get(id)
    if(!p||!q)continue
    if(p.greenSpike)bracket.greenBefore++
    if(q.greenSpike)bracket.greenAfter++
    if(p.greenSpike&&q.greenSpike)bracket.greenBoth++
    if((p.greenSpike||q.greenSpike||changed)&&bracket.examples.length<24)
      bracket.examples.push({id,clock:a.clock,changed,before:a.green,after:b.green})
  }
  return {band,sha256:createHash('sha256').update(log).digest('hex'),summary,orders,bracket,pairs,compared,sharedDark,outputOnlyDark,
    events:events.sort((a,b)=>a.clock-b.clock)}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [src,dst,band]=process.argv.slice(2)
  const r=analyze(fs.readFileSync(src,'utf8'),band)
  fs.writeFileSync(dst,JSON.stringify(r)+'\n',{flag:'wx'})
  console.log({...r,events:r.events.length})
}
