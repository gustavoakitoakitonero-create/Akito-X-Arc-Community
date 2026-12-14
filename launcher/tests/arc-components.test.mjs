// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import ts from 'typescript'
import { ptBR } from '../src/locales/pt-BR.ts'

const src = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8')
const render = ts.transpile(src.slice(src.indexOf('function runtimeFolderFor('), src.indexOf('function drawRuntimeProgress(')), { target: ts.ScriptTarget.ES2022 })
function panel(last, loading = false) {
  const packages = ['agility','sdl','xess','fsr'].map((id,i)=>({
    id, title: id, folder: id, detail: '', status: i===3 ? last : 'Verified',
    missing: i===3 && last==='Missing' ? [id] : [], mismatched: i===3 && last==='Installed' ? [id] : []
  }))
  return runInNewContext(render + '\nrenderRuntimes()', {
    packages, runtimeLoading: loading, runtimesChecked: !loading, runtimeBusy: false,
    larpRootDir: ()=> 'test', config: {paths:{larpExe:'test'}},
    runtimeHighlights: {}, icons: new Proxy({}, {get:()=>''}), t: k=> ptBR[k] ?? k, esc: String
  })
}
test('Arc component totals and actions reflect verified, mismatched, missing and pending states',()=>{
  const full = panel('Verified')
  assert.match(full,/4\/4 /)
  assert.match(full,/Todos os componentes verificados/)
  const mixed = panel('Installed')
  assert.match(mixed,/3\/4 /)
  assert.match(mixed,/Componentes a revisar/)
  assert.doesNotMatch(mixed,/Todos os componentes verificados/)
  assert.match(mixed,/data-runtime="all" data-unavailable="true" disabled/)
  const missing = panel('Missing')
  assert.match(missing,/Instalar ausentes compatíveis \(1\)/)
  assert.match(missing,/data-runtime="all" data-unavailable="false"/)
  assert.match(panel('Missing',true),/data-runtime="all" data-unavailable="true" disabled/)
})
