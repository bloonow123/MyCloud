import { EditorState, StateEffect, StateField, Text } from '@codemirror/state'
import { invertedEffects } from '@codemirror/commands'

// CodeMirror counts one UTF-16 unit per line break. Keep only the separators
// alongside that document: one character per break, no competing copy of text.
const restore = StateEffect.define<string>()
const separators = StateField.define<string>({
  create: () => '',
  update(previous, tr) {
    // Grouped undo events restore the oldest snapshot, which CM appends last.
    for (let i = tr.effects.length - 1; i >= 0; i--) {
      const effect = tr.effects[i]
      if (effect.is(restore)) return effect.value
    }
    if (!tr.docChanged) return previous
    let next = '', consumed = 0
    const before = tr.startState.doc
    tr.changes.iterChanges((from, to, _a, _b, inserted) => {
      const first = before.lineAt(from).number - 1
      const end = before.lineAt(to).number - 1
      const count = inserted.lines - 1
      if (count === end - first) return
      // New lines inherit local style; a replacement keeps the existing breaks first.
      const saved = previous.slice(first, Math.min(first + count, end))
      next += previous.slice(consumed, first) + saved.padEnd(count, previous[first] ?? previous.at(-1) ?? 'n')
      consumed = end
    })
    return next + previous.slice(consumed)
  },
})

function split(raw: string) {
  const body = raw.startsWith('\uFEFF') ? raw.slice(1) : raw
  const doc = Text.of(body.split(/\r\n?|\n/))
  const breaks = Array.from(body.matchAll(/\r\n?|\n/g), m => m[0] === '\r\n' ? 'd' : m[0] === '\r' ? 'r' : 'n').join('')
  return { raw, doc, breaks }
}

export function editorText(raw: string) {
  let saved = split(raw)
  return {
    get doc() { return saved.doc },
    extensions: [
      separators.init(() => saved.breaks),
      invertedEffects.of(tr => {
        if (!tr.docChanged) return []
        let hasBreakEdits = false
        tr.changes.iterChanges((from, to, _start, _end, inserted) => {
          const doc = tr.startState.doc
          if (inserted.lines - 1 !== doc.lineAt(to).number - doc.lineAt(from).number) hasBreakEdits = true
        })
        return hasBreakEdits ? [restore.of(tr.startState.field(separators))] : []
      }),
    ],
    dirty: (state: EditorState) => !saved.doc.eq(state.doc),
    serialize(state: EditorState) {
      if (saved.doc.eq(state.doc)) return saved.raw
      const breaks = state.field(separators)
      let row = 0
      const text = state.doc.toString().replaceAll('\n', () => {
        const mark = breaks[row++]
        return mark === 'd' ? '\r\n' : mark === 'r' ? '\r' : '\n'
      })
      return saved.raw.startsWith('\uFEFF') ? '\uFEFF' + text : text
    },
    // This can acknowledge an earlier revision while the user keeps typing.
    markSaved(text: string) { saved = split(text) },
  }
}
