// Run with node --test tests/bold-weight.mjs. Bold text goes through
// BoldWeight.qml, so a variable font is not thickened twice, and the window's
// own text is drawn natively, so small letters keep their dots (not a visual
// test).
import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';

const root = new URL('../', import.meta.url);
const files = ['Panel.qml', ...fs.readdirSync(new URL('components/', root), {recursive: true})
  .filter(f => f.endsWith('.qml')).map(f => 'components/' + f)];
const read = file => fs.readFileSync(new URL(file, root), 'utf8');

test('nothing asks for bold directly', () => {
  for (const file of files) {
    assert.doesNotMatch(read(file), /font\.bold:/, file);
    if (!file.endsWith('BoldWeight.qml')) assert.doesNotMatch(read(file), /Font\.(Demi|Extra)?Bold\b/, file);
  }
});

test('a section header from the shell gets the same weight', () => {
  for (const file of files) {
    for (const [block] of read(file).matchAll(/^( *)PanelSectionHeader \{[\s\S]*?^\1\}/gm))
      assert.match(block, /font\.weight: root\.app\.boldWeight/, file);
  }
});

test('bold in the mail follows the reading face', () => {
  const reader = read('components/Reader.qml');
  assert.match(reader, /BoldWeight \{ id: boldFace; font\.family: root\.readingFamily \}/);
  assert.match(reader, /b, strong, th, h3, h4 \{ font-weight: " \+ boldWeight/);
});

test('text in the shell face is drawn natively', () => {
  for (const file of files) {
    for (const [block, , type] of read(file).matchAll(/^( *)(?:[\w. ]+: )?(\w+) \{(?:(?!^ *(?:[\w. ]+: )?[A-Z]\w* \{)[\s\S])*?^\1\}/gm))
      if (type === 'Text' && block.includes('font.family: Style.font.family'))
        assert.match(block, /renderType: Text\.NativeRendering/, file + '\n' + block);
  }
});
