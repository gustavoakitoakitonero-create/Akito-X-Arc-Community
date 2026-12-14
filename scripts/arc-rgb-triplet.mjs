// SPDX-License-Identifier: GPL-3.0-or-later
// Offline, quantized averages only. Never embed raw log lines or textures.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {analyze} from './arc-rgb-stages.mjs'
const [file,report,dest]=process.argv.slice(2)
const log=fs.readFileSync(file,'utf8')
const stamp=createHash('sha256').update(log).digest('hex')
if(JSON.parse(fs.readFileSync(report,'utf8')).sha256!==stamp)throw Error('Fonte diferente')
const data=analyze(log)
const candidates=data.events.filter(e=>e.stage==='input'&&(e.dark.length>=4||e.greenSpike||e.tint.length>=4))
const rows=new Map()
for(const line of log.split('\n')){
  if(!line.includes('Arc RGB rows stage="input"'))continue
  const m=line.match(/ pair=(\d+) .* rgb=([a-f0-9]{864})\s*$/)
  if(!m)throw Error('RGB inválido')
  const id=Number(m[1])
  rows.set(id,rows.has(id)?null:m[2].match(/.{12}/g).map(s=>s.match(/.{4}/g).map(x=>parseInt(x,16))))
}
if(!candidates.length)throw Error('Sem eventos')
const events=candidates.map(e=>{
  const cells=[-1,0,1].map(i=>rows.get(e.id+i))
  if(cells.some(v=>!v))throw Error('Vizinhos ausentes')
  return {id:e.id,clock:e.clock,green:e.greenPixels,black:e.black,cells,hot:[...e.tint,...e.green,...e.dark]}
}).sort((a,b)=>b.hot.length-a.hot.length)
const html='<!doctype html><html lang="pt-BR"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'+
'<title>Akito X Arc · Variações de cor</title><style>'+
'body{background:#11151c;color:#edf4ff;font:16px/1.45 system-ui;max-width:980px;margin:5vh auto;padding:16px}small{color:#8cccef;overflow-wrap:anywhere}h1{line-height:1.1}select,button{background:#243348;color:inherit;padding:9px;border:1px solid #53647a;border-radius:4px}div{display:grid;grid-template-columns:repeat(24,1fr);gap:1px}button{min-width:0;padding:0;height:30px;border:none;border-radius:0}button:focus,button[aria-pressed=true]{outline:2px solid white;z-index:1}article{margin:15px 0}output{display:block;margin-top:20px;background:#1d2736;padding:14px;font:15px/1.6 monospace;white-space:pre-wrap}</style>'+
'<small>AKITO X ARC &nbsp; / &nbsp; INTEL ARC B580 &nbsp; / &nbsp; DIRECTX 12</small><h1>Entrada de cor do XeSS</h1>'+
'<p>Selecione um evento e clique numa célula para comparar a mesma posição em três chamadas consecutivas. Cada grade mostra só três linhas da textura, a 25%, 50% e 75% da altura. Cada célula é a média de um trecho horizontal.</p>'+
'<label>Chamada <select id="pick"></select></label><p id="stats"></p><main></main><output></output>'+
'<p>Valores em unidades de 1/4096. A prévia aplica a mesma curva de brilho às três grades. Estas amostras são da textura de entrada lida após a chamada. A captura não comprova a aparência no monitor nem a causa.</p><small>SHA-256 do log '+stamp+'</small>'+
'<script>const data='+JSON.stringify(events)+';'+
'('+function(){
 const pick=document.querySelector('select'),main=document.querySelector('main')
 data.forEach((v,i)=>pick.add(new Option('#'+v.id+' · relógio '+v.clock,i)))
 function show(){
  const e=data[+pick.value]
  main.replaceChildren()
  document.querySelector('#stats').textContent='Amostra central com '+e.green+' pixels verdes e '+e.black+' quase pretos nas três linhas.'
  function highlight(i){
   main.querySelectorAll('button').forEach((b,k)=>b.setAttribute('aria-pressed',String(i===k%72)))
   document.querySelector('output').textContent='Linha '+[25,50,75][Math.floor(i/24)]+'% · segmento '+(i%24)+' (0–23)\n'+e.cells.map((a,j)=>['Antes  ','Durante','Depois '][j]+'    RGB  '+a[i].join('  ')).join('\n')
  }
  e.cells.forEach((cells,j)=>{
   const article=document.createElement('article'),div=document.createElement('div')
   article.textContent=['Antes','Durante','Depois'][j]+' · '+(e.id+j-1)
   cells.forEach((v,i)=>{
    const b=document.createElement('button')
    b.style.backgroundColor='rgb('+v.map(c=>Math.round(255*Math.pow(c/(c+512),1/2.2))).join(',')+')'
    b.title='RGB '+v.join(' / ');b.setAttribute('aria-label',b.title)
    b.onclick=()=>highlight(i);div.append(b)
   })
   article.append(div);main.append(article)
  })
  highlight(e.hot[0]??0)
 }
 pick.onchange=show;show()
}.toString()+' )()</script></html>'
fs.writeFileSync(dest,html,{flag:'wx'})
console.log(events.length,events[0].id,stamp)
