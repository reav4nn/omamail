// QML gives every property a change signal called <name>Changed. A function
// or a second property with that name keeps the whole file from loading. An
// id hides a function or property of the same name from the code in the file.
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { test } from 'node:test'

const root = new URL('..', import.meta.url)
const files = ['', 'components/'].flatMap(dir =>
  readdirSync(new URL(dir, root)).filter(name => name.endsWith('.qml')).map(name => dir + name))

for (const file of files)
  test(`${file} declares every name once`, () => {
    const seen = new Set()
    for (const line of readFileSync(new URL(file, root), 'utf8').split('\n')) {
      const property = line.match(/^  (?:default |required |readonly )*property (?:alias|[\w.<>]+) (\w+)/)?.[1]
      const other = line.match(/^  (?:function|signal) (\w+)/)?.[1] ?? line.match(/^\s*id: (\w+)/)?.[1]
      for (const name of property ? [property, `${property}Changed`] : other ? [other] : []) {
        assert.ok(!seen.has(name), `${name} is declared twice`)
        seen.add(name)
      }
    }
    assert.ok(seen.size)
  })
