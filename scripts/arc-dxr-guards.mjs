// SPDX-License-Identifier: GPL-3.0-or-later
// Only the direct, single-predecessor guard emitted by the Arc replacements.
// Other control flow needs manual review. Does not execute any DXIL.
import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {readFileSync, readdirSync} from 'node:fs'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

export function inspect(ir) {
  const status=new Map(), tests=new Map(), edges=new Map(), getters=[]
  let block='0', sites=0
  for (const row of ir.split(/\r?\n/)) {
    const l=row.trim()
    const label=l.match(/^; <label>:(\d+)\s+; preds = (.*)$/)
    if (label) {
      block=label[1]
      if (label[2] !== '%'+edges.get(block)?.source) edges.delete(block)
    } else if (l.startsWith('; <label>:')) throw Error('Unsupported block format')
    if (/call void @dx\.op\.rayQuery_TraceRayInline\(/.test(l)) sites++
    const state=l.match(/^(%\d+) = call \w+ @dx\.op\.rayQuery_State\w+\.\w+\(i32 (\d+), i32 (%\d+)[,)]/)
    if (state) {
      const [,ssa,op,rq]=state
      if (op==='184') status.set(ssa,rq)
      if (['192','194','207','208','209','210','215'].includes(op)) getters.push({block,rq})
    }
    const cmp=l.match(/^(%\d+) = icmp (eq|ne) i32 (%\d+), 1$/)
    if (cmp && status.has(cmp[3])) tests.set(cmp[1],{eq:cmp[2]==='eq',rq:status.get(cmp[3])})
    const branch=l.match(/^br i1 (%\d+), label %(\d+), label %(\d+)/)
    if (branch && tests.has(branch[1]) && branch[2]!==branch[3]) {
      const {eq,rq}=tests.get(branch[1])
      edges.set(branch[eq?2:3],{rq,source:block})
    }
  }
  const guarded=getters.filter(g=>edges.get(g.block)?.rq===g.rq).length
  return {sites,getters:getters.length,guarded,review:getters.length-guarded}
}

if (process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href) {
  const dir=process.argv[2]
  const dxc=join(process.env['ProgramFiles(x86)'],'Windows Kits','10','bin','10.0.28000.0','x64','dxc.exe')
  const expected=new Map([
    ['3592426e3e9142d8',[8,49]],
    ['f22a76fcb967ee59',[5,21]],
    ['36f04a4ed0ad1d9b',[4,21]],
    ['3d121c93c7f9a057',[2,7]],
    ['9ac4b1d124bf5473',[3,7]],
    ['a74a0746279f960d',[3,14]],
    ['aeb93e0888250bd3',[3,14]],
    ['b58eb3ca6ee46427',[8,49]],
    ['be59cd593738e557',[3,3]],
    ['306e8053bb5c7b83',[5,21]],
    ['3adb6fc86da11a5b',[3,7]],
    ['a1b20bc47e3c9597',[4,4]],
  ])
  const rows=[]
  for (const file of readdirSync(dir).sort()) {
    if (!file.endsWith('.dxil')) continue
    const id=file.split('.')[0]
    const required=file.endsWith('.compute.dxil') && expected.get(id)
    if (!required && !process.argv.includes('--inventory')) continue
    const path=join(dir,file)
    const ir=execFileSync(dxc,['-dumpbin',path],{encoding:'utf8',maxBuffer:32*1024*1024,windowsHide:true})
    const row={file,...inspect(ir),sha256:createHash('sha256').update(readFileSync(path)).digest('hex')}
    rows.push(row)
    if (required) {
      expected.delete(id)
      if (row.sites!==required[0] || row.getters!==required[1] || row.review!==0) process.exitCode=1
    }
  }
  if (expected.size) throw Error('Missing compute replacements: '+[...expected.keys()].join(', '))
  console.log(JSON.stringify(rows,null,2))
}
