import test from 'node:test'
import assert from 'node:assert/strict'
import { resolveCapture } from '../src/capture.ts'

const anchor = () => 'a'.repeat(32)
const selectLines = (source, start, end) => ({
  start, end, text: source.text.split(/\r?\n/).slice(start, end).join('\n'),
})

const sampleSource = {
  id: 'note-1',
  revision: 4,
  text: [
    '# 简介',
    '第一段文字。',
    '第二段文字。',
    '',
    '## 推导',
    '$$',
    'E = mc^2',
    '$$',
    '',
    '结语一段。',
    '',
  ].join('\n'),
  choices: [
    { kind: 'section', label: '简介', start: 0, end: 10 },
    { kind: 'section', label: '推导', start: 4, end: 10 },
    { kind: 'element', label: '公式块 · $$', start: 5, end: 8 },
  ],
}

test('capture: whole page captures page binding or falls back to grey point on empty page', () => {
  const whole = resolveCapture(sampleSource, '相对论', undefined, anchor)
  assert.equal('blank' in whole, false)
  assert.equal(whole.name, '相对论')
  assert.equal(whole.home, null)
  assert.equal(whole.bindings.length, 1)
  assert.deepEqual(whole.bindings[0], {
    note: 'note-1',
    title: '相对论',
    revision: 4,
    anchor: null,
    kind: 'page',
    start: 0,
    end: 11,
    state: 'ok',
  })

  const empty = resolveCapture({ id: 'empty-1', revision: 1, text: '  \n\t\n ', choices: [] }, '空白页', undefined, anchor)
  assert.equal('blank' in empty, false)
  assert.equal(empty.name, '空白页')
  assert.equal(empty.home, 'empty-1')
  assert.deepEqual(empty.bindings, [])
  assert.match(empty.notice, /尚无正文/)
})

test('capture: heading selection resolves to full section and element selection expands to complete element', () => {
  const sec = resolveCapture(sampleSource, '相对论', selectLines(sampleSource, 4, 5), anchor)
  assert.equal('blank' in sec, false)
  assert.equal(sec.name, '推导')
  assert.equal(sec.bindings[0].kind, 'section')
  assert.equal(sec.bindings[0].start, 4)
  assert.equal(sec.bindings[0].end, 10)
  assert.equal(sec.bindings[0].anchor, anchor())

  const elem = resolveCapture(sampleSource, '相对论', selectLines(sampleSource, 6, 7), anchor)
  assert.equal('blank' in elem, false)
  assert.equal(elem.name, '相对论')
  assert.equal(elem.bindings[0].kind, 'element')
  assert.equal(elem.bindings[0].start, 5)
  assert.equal(elem.bindings[0].end, 8)
})

test('capture: selecting all beats a sole section or block, but expanding a local selection does not', () => {
  const block = {
    ...sampleSource,
    text: '\n```js\nabc()\n```\n',
    choices: [{ kind: 'element', label: '代码', start: 1, end: 4 }],
  }
  for (const source of [sampleSource, block]) {
    const { start, end, kind } = source.choices[0]
    const all = resolveCapture(source, '全文', { start, end, text: source.text.trim() }, anchor)
    assert.equal(all.bindings[0].kind, 'page')
    assert.equal(all.bindings[0].anchor, null)
    const local = resolveCapture(source, '全文', selectLines(source, start, start + 1), anchor)
    assert.equal(local.bindings[0].kind, kind)
    assert.equal(local.bindings[0].end, end)
    assert.equal(local.bindings[0].anchor, anchor())
  }
})

test('capture: line boundaries do not turn a partial or blank inline selection into a whole page', () => {
  const source = { ...sampleSource, text: '甲  乙', choices: [] }
  const line = { start: 0, end: 1 }
  assert.deepEqual(resolveCapture(source, '标题', { ...line, text: '  ' }, anchor), { blank: true })
  assert.equal(resolveCapture(source, '标题', { ...line, text: '甲' }, anchor).bindings[0].kind, 'range')
})

test('capture: range overlapping an element expands to cover complete element and full non-blank selection becomes page', () => {
  const overlapped = resolveCapture(sampleSource, '相对论', selectLines(sampleSource, 4, 7), anchor)
  assert.equal('blank' in overlapped, false)
  assert.equal(overlapped.bindings[0].kind, 'range')
  assert.equal(overlapped.bindings[0].start, 4)
  assert.equal(overlapped.bindings[0].end, 8)
  assert.equal(overlapped.name, '推导')

  const plainSource = {
    id: 'note-2',
    revision: 2,
    text: '第一段\r\n第二段\r\n',
    choices: [],
  }
  const all = resolveCapture(plainSource, '纯正文', selectLines(plainSource, 0, 3), anchor)
  assert.equal('blank' in all, false)
  assert.equal(all.bindings[0].kind, 'page')
  assert.equal(all.bindings[0].anchor, null)
  assert.equal(all.bindings[0].start, 0)
  assert.equal(all.bindings[0].end, 3)

  const partial = resolveCapture(sampleSource, '相对论', selectLines(sampleSource, 1, 3), anchor)
  assert.equal('blank' in partial, false)
  assert.equal(partial.bindings[0].kind, 'range')
  assert.equal(partial.bindings[0].start, 1)
  assert.equal(partial.bindings[0].end, 3)
  assert.equal(partial.name, '相对论')
})

test('capture: blank selection returns blank flag and heading names sanitize control chars and length', () => {
  const blank = resolveCapture(sampleSource, '相对论', selectLines(sampleSource, 3, 4), anchor)
  assert.deepEqual(blank, { blank: true })

  const longHeading = '# ' + '甲'.repeat(130) + '\t\u0007'
  const res = resolveCapture(
    { id: 'note-3', revision: 1, text: longHeading + '\n正文\n补充', choices: [] },
    '标题',
    { start: 0, end: 2, text: longHeading + '\n正文' },
    anchor,
  )
  assert.equal('blank' in res, false)
  assert.equal([...res.name].length, 120)
  assert.equal(/[\x00-\x1f\x7f]/.test(res.name), false)
})
