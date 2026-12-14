// SPDX-License-Identifier: GPL-3.0-or-later
// Read-only audit of a local launcher log and the original HUNG-02 catalog.
import fs from 'node:fs'
import {collectIncidents} from './arc-dred.mjs'
import {join,relative,resolve} from 'node:path'
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
const [log,dir]=process.argv.slice(2)
const digest=data=>createHash('sha256').update(data).digest('hex').toUpperCase()
const hash=p=>digest(fs.readFileSync(p))
const original='3221631742f720fdd718ed6f9d1ca0d39b1e5cbd'
const src=execFileSync('git',['show',original+':launcher/src-tauri/src/runtimes.rs'],{encoding:'utf8'})
const manifest=join(dir,'SHA256.csv')
if(hash(manifest)!=='239502CF9FC48AB9B640232BB72287902E744669DA4C23C9AD5A54CB9C69D67D') throw Error('Package manifest differs')
const pins=new Map(),catalog=new Map()
for(const [,p,h] of fs.readFileSync(manifest,'utf8').matchAll(/^"([^"]+)","([0-9a-f]{64})",/gim)) pins.set(p.replaceAll('\\','/'),h.toUpperCase())
if(pins.size!==194)throw Error('incomplete manifest')
for(const [,id,folder,members] of src.matchAll(/Package \{\s+id: "([^"]+)",[\s\S]*?folder: "([^"]*)",[\s\S]*?members: &\[([\s\S]*?)\],\s*\}/g)){
 for(const [,name,sha] of members.matchAll(/Member::new\(\s*"([^"]+)",\s*"[^"]*",\s*"([0-9a-f]{64})"/gi)){
  catalog.set([folder,name].filter(Boolean).join('/'),{id,sha:sha.toUpperCase()})
 }
}
const files=new Map()
function tree(path){
 for(const entry of fs.readdirSync(path,{withFileTypes:true})){
  const p=join(path,entry.name)
  if(entry.isSymbolicLink())throw Error('Unexpected link')
  if(entry.isDirectory())tree(p)
  else if(entry.isFile()&&resolve(p)!==resolve(manifest)) files.set(relative(dir,p).replaceAll('\\','/'),hash(p))
 }
}
tree(dir)
const components=[...new Set([...files.keys(),...pins.keys(),...catalog.keys()])].filter(p=>catalog.has(p)||!pins.has(p)||files.get(p)!==pins.get(p)).map(p=>{
 const m=catalog.get(p),actual=files.get(p)
 return {path:p,package:m?.id,inRelease:pins.has(p),actual,pin:m?.sha,verified:!!actual&&m?.sha===actual}
})
const data=fs.readFileSync(log)
const incidents=collectIncidents(data.toString('utf8'))
const changed=[...pins].filter(([p,h])=>files.get(p)!==h).map(([p])=>p)
console.log(JSON.stringify({original,logSha256:digest(data),originalFiles:pins.size,changed,catalogEntries:catalog.size,components,incidents},null,2))
if(changed.length||components.some(x=>!x.verified)||!incidents.length)process.exitCode=1
