// SPDX-License-Identifier: GPL-3.0-or-later
// Stratify by counts, not frame index. Does not match camera, shaders or geometry.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import {analyse,probeMode} from './arc-benchmark.mjs'
import {inspectScene} from './arc-scene.mjs'

const check=(ok,why)=>{if(!ok)throw Error(why)}
const round=x=>+x.toFixed(4)
const hash=x=>createHash('sha256').update(x).digest('hex')
const rows=x=>x.trimEnd().split(/\r?\n/).slice(1).map(l=>l.split(',').map(Number))
const mean=(a,f)=>a.reduce((s,r)=>s+f(r),0)/a.length
function load(stem) {
  const read=s=>fs.readFileSync(stem+s,'utf8')
  const txt=read('.txt'),csv=read('.csv'),scene=read('.scene.csv')
  const base=analyse(csv), validation=inspectScene(scene,csv)
  check(probeMode(txt,true)==='5x32'&&/^api=D3D12\r?$/m.test(txt)&&
    txt.split(/\r?\n/).filter(x=>x.startsWith('frame_generation=')).join()==='frame_generation=off','base frames only')
  check(!validation.coverage.missing&&!validation.coverage.discontinuities&&
    txt.split(/\r?\n/).includes('frames='+base.frames),'incomplete samples')
  const work=rows(scene)
  const data=rows(csv).map(([i,t,d,,fg,prep,,gpu,worker,,,feed,pso],j)=>{
    check(!fg&&i===work[j][0],'wrong sample')
    return {ms:t/1000,draws:d,dispatches:work[j][5],prep:prep/1000,gpuWait:gpu/1000,
      workerWait:worker/1000,heap:feed/1000,pso:pso/1000,late:+(t>1e6/30)}
  })
  return {csv:hash(csv),scene:hash(scene),samples:data.length,data}
}
export function match(a,b,width=500,minimum=15) {
  check(Number.isInteger(width)&&width>0&&Number.isInteger(minimum)&&minimum>0,'invalid parameters')
  const group=records=>{
    const m=new Map()
    for(const r of records){
      const key=[Math.floor(r.draws/width),Math.floor(r.dispatches/width)].join('/')
      if(!m.has(key))m.set(key,[])
      m.get(key).push(r)
    }
    return m
  }
  const A=group(a),B=group(b)
  const strata=[]
  for(const [key,left] of A){
    const right=B.get(key)??[],weight=Math.min(left.length,right.length)
    if(weight>=minimum)strata.push({key,weight,left,right})
  }
  check(strata.length,'no shared strata')
  const weight=strata.reduce((s,r)=>s+r.weight,0)
  function aggregate(side){
    const fields=Object.keys(a[0])
    const avg=Object.fromEntries(fields.map(k=>[k,round(strata.reduce((s,r)=>s+r.weight*mean(r[side],x=>x[k]),0)/weight)]))
    return {...avg,rate:round(1000/avg.ms)}
  }
  return {width,minimum,groups:strata.length,mass:weight,coverageA:round(weight/a.length),coverageB:round(weight/b.length),
    a:aggregate('left'),b:aggregate('right')}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href){
  const [first,second,out]=process.argv.slice(2)
  const {data:a,...left}=load(first),{data:b,...right}=load(second)
  check(left.csv!==right.csv&&left.scene!==right.scene,'same input')
  const result={left,right,comparisons:[250,500,1000].map(w=>match(a,b,w)),
    scope:'Common mass by draws and dispatches. Means weighted by smaller bin population. Not paired frames. Late is the fraction over 33.33 ms. Overlapping timers.'}
  fs.writeFileSync(out,JSON.stringify(result,null,2)+'\n',{flag:'wx'})
  console.log(result.comparisons[1])
}
