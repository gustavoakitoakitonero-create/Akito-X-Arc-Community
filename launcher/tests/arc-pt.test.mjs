import test from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import ts from 'typescript'
import { ptBR } from '../src/locales/pt-BR.ts'

const read = name => readFileSync(new URL(name, import.meta.url), 'utf8')

test('pt-BR covers launcher messages and the options shared with the runtime', () => {
  const source = ts.createSourceFile('main.ts', read('../src/main.ts'), ts.ScriptTarget.Latest, true)
  const missing = new Set()
  const check = key => { if (!Object.hasOwn(ptBR, key) || !ptBR[key].trim()) missing.add(key) }
  function visit(node) {
    if (ts.isCallExpression(node) && node.expression.getText() === 't' && ts.isStringLiteral(node.arguments[0])) {
      check(node.arguments[0].text)
    }
    if (ts.isStringLiteral(node)) assert.ok(!node.text.includes('$' + '{esc(t('), 'unevaluated template expression')
    ts.forEachChild(node, visit)
  }
  visit(source)
  const settings = read('../../crates/larp-game/src/settings.rs')
  for (const [, label, help] of settings.matchAll(/^\s*untested\("[^"]+", "([^"]+)", "([^"]+)"/gm)) {
    check(label)
    check(help)
  }
  for (const [, help] of settings.matchAll(/^\s*about: "([^"]+)"/gm)) check(help)
  assert.deepEqual([...missing], [])
  const params = value => (value.match(/\{\d+\}/g) ?? []).sort()
  for (const [key, text] of Object.entries(ptBR)) {
    assert.deepEqual(params(key), params(text), key)
  }
})
