import { StateEffect, StateField } from '@codemirror/state'
import { Decoration, EditorView } from '@codemirror/view'
import type { Session } from './session'

export type Destination = { id: string; line?: number; revision?: number; query?: string }

const mark = StateEffect.define<{ from: number; to: number } | null>()
export function clearHighlight(view: EditorView) {
  if (view.state.field(searchHighlight).size) view.dispatch({effects:mark.of(null)})
}
// Highlight the result without selecting text that the next keystroke could replace.
export const searchHighlight = StateField.define({
  create: () => Decoration.none,
  update(previous, transaction) {
    const hit = transaction.effects.find(effect => effect.is(mark))
    if (hit) {
      if (!hit.value) return Decoration.none
      const { from, to } = hit.value
      return Decoration.set([Decoration.mark({class:'lookup-match'}).range(from, to)])
    }
    return transaction.docChanged || transaction.selection ? Decoration.none : previous
  },
  provide: field => EditorView.decorations.from(field),
})

export function locate(view: EditorView, session: Pick<Session,'status'|'revision'>, hit: Destination) {
  const { line, query } = hit
  if (!line || !query) return ''
  if (session.status !== 'clean') return '此页有本机修改，已保留原位置。可用 Ctrl+F 查找当前输入。'
  if (hit.revision && hit.revision > session.revision) return '此标签是旧版本，已保留原位置。请关闭标签后重新打开此页。'
  const stale = '当前页与命中版本不符，已保留原位置。请重新搜索。'
  const { doc } = view.state
  if (hit.revision !== session.revision || line < 1 || line > doc.lines) return stale
  const row = doc.line(line)
  const match = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g,'\\$&'),'iu').exec(row.text)
  if (!match) return stale
  const from = row.from + match.index
  view.dispatch({
    selection:{anchor:from},
    effects:[mark.of({from,to:from+match[0].length}), EditorView.scrollIntoView(from,{y:'center'})],
  })
  view.focus()
  return '正文 · 第 ' + line + ' 行'
}
