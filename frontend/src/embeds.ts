import { isolateHistory } from '@codemirror/commands'
import { EditorView, WidgetType } from '@codemirror/view'
import type { KnowledgePoint } from './points'
import { desktopCall, desktopLibrary } from './desktop/api'

export type OpenPage = (id: string, anchor?: string) => void
export type PointNavigation = {
  resolve:(id:string)=>KnowledgePoint|undefined
  open:(id:string)=>void
}
export type EmbedActions = {
  points: PointNavigation
  open: OpenPage
  confirm: (message:string) => boolean | Promise<boolean>
  repair: (id: string, anchor: string) => void
  warn: (message: string) => void
  render: (root: HTMLElement, text: string, open: OpenPage, points:PointNavigation) => void
}

const states = {
  ok: '', missing: '来源或范围已失效', unresolved: '引用范围待定位',
  limit: '内容过多，已停止展开', incomplete: '内容不完整，暂不能转为正文',
}
type Source = {
  library: string
  id: string
  title: string
  revision: number
  anchor: string | null
  start: number | null
  end: number | null
  state: keyof typeof states
  token: string | null
  parts: {text:string}[]
}

function button(label:string, action:()=>void) {
  const btn = document.createElement('button')
  btn.type = 'button'
  btn.textContent = label
  btn.onclick = event => {
    event.preventDefault()
    action()
  }
  return btn
}

// Keep async work on the mounted DOM, not on immutable widget descriptions.
// CodeMirror can reuse the same DOM after edits that move an entry up or down.
const mounted = new WeakMap<HTMLElement, {load:()=>void; dispose:()=>void}>()

export function refreshEmbeds(view:EditorView) {
  for (const el of view.dom.querySelectorAll<HTMLElement>('.mc-embed')) mounted.get(el)?.load()
}

export class Embed extends WidgetType {
  constructor(readonly raw:string, readonly id:string, readonly anchor:string|null,
              readonly actions:EmbedActions, readonly point?:KnowledgePoint) { super() }

  eq(other:Embed) {
    return this.raw===other.raw && this.point===other.point
  }

  toDOM(view:EditorView) {
    const { id, anchor, raw, actions, point } = this
    const root = document.createElement('div')
    root.className = 'mc-embed'
    root.contentEditable = 'false'
    root.dataset.id = id
    if (anchor) root.dataset.anchor = anchor
    let active: AbortController
    const observer = new ResizeObserver(()=>view.requestMeasure())
    observer.observe(root)

    function entry() {
      if (!root.isConnected || view.dom.hidden || view.compositionStarted ||
          root.closest('[inert]') || document.querySelector('dialog[open]')) return
      const row = view.state.doc.lineAt(view.posAtDOM(root))
      if (row.text === raw) return row
    }
    function editEntry() {
      const row = entry()
      if (!row) return
      view.dispatch({selection:{anchor:row.from + raw.indexOf('[') + 1}})
      view.focus()
    }
    async function detach(source:Source, btn:HTMLButtonElement) {
      const row = entry()
      const before = view.state.doc
      const request = active
      if (!row || !source.token || !desktopLibrary.value) return
      if (!await actions.confirm('将当前嵌入转为独立正文，内部引用改为普通链接或文字？只修改本机草稿，之后不再跟随原文。') ||
          request.signal.aborted || view.state.doc!==before || entry()?.from!==row.from) return
      btn.disabled = true
      try {
        const data = await desktopCall<{text:string}>(source.library,'detach',{
          id,anchor,token:source.token,draft:before.toString(),line:row.number-1,
        })
        if (request.signal.aborted) return
        if (typeof data.text !== 'string' || !data.text.trim()) {
          actions.warn('未能核实完整内容，已保留引用入口。')
          void load()
          return
        }
        if (view.state.doc !== before || entry()?.from !== row.from) {
          actions.warn('页面或正文已变化，未替换引用入口。')
          return
        }
        view.dispatch({
          changes:{from:row.from,to:row.to,insert:data.text},
          selection:{anchor:row.from}, scrollIntoView:true,
          annotations:isolateHistory.of('full'), userEvent:'input.detach',
        })
        view.focus()
      } catch (error) {
        if (!request.signal.aborted) actions.warn((error instanceof Error ? error.message : '未能核实来源')+'，已保留引用入口。')
      } finally {
        if (!request.signal.aborted) btn.disabled = false
      }
    }

    function node(source:Source):HTMLElement {
      const panel = document.createElement('details')
      panel.className = 'mc-embed-node'
      panel.dataset.id = source.id
      panel.dataset.state = source.state
      panel.open = true
      const heading = document.createElement('summary')
      const title = button(point?.name ?? source.title, ()=>point
        ? actions.points.open(point.id) : actions.open(source.id,source.anchor ?? undefined))
      title.className = 'mc-embed-source'
      title.title = title.ariaLabel = '打开来源：' + (point?.name ?? source.title)
      const label = document.createElement('span')
      label.textContent = !source.anchor ? '整页' : source.start === null ? '片段'
        : source.start + 1 === source.end ? '第 '+source.end+' 行' : '第 '+(source.start+1)+'–'+source.end+' 行'
      heading.append('引用', title, label)
      if (!point && source.anchor && (source.state === 'missing' || source.state === 'unresolved')) {
        heading.append(button('重新定位',()=>actions.repair(source.id,source.anchor!)))
      }
      const convert = button('转为正文',()=>void detach(source,convert))
      convert.className = 'mc-embed-detach'
      convert.disabled = !source.token || source.state !== 'ok'
      heading.append(button('显示入口源码',editEntry),convert)
      const body = document.createElement('div')
      body.className = 'mc-embed-body'
      if (source.state !== 'ok') {
        const issue = document.createElement('div')
        issue.className = 'mc-embed-issue'
        issue.textContent = states[source.state]
        body.append(issue)
      }
      for (const part of source.parts) actions.render(body,part.text,actions.open,actions.points)
      panel.append(heading,body)
      return panel
    }

    async function load() {
      active?.abort()
      const request = active = new AbortController()
      const library=desktopLibrary.value
      if (!library) return
      const previous = root.querySelector('details')
      if (previous) {
        // Keep the block height stable while fetching the new source version.
        const convert = previous.querySelector<HTMLButtonElement>('.mc-embed-detach')
        if (convert) convert.disabled = true
      } else root.textContent = '正在读取引用…'
      try {
        const data = await desktopCall<Source>(library,'preview',{id,anchor})
        if (request.signal.aborted) return
        if (data.id !== id || data.anchor !== anchor) throw new Error()
        if (point?.binding && (data.start!==point.binding.start || data.end!==point.binding.end ||
            data.revision!==point.binding.revision)) {
          root.textContent='原文已变化，请刷新知识点。'
          return
        }
        const tree = node(data)
        if (previous?.open === false) tree.removeAttribute('open')
        root.replaceChildren(tree)
      } catch {
        if (request.signal.aborted) return
        root.replaceChildren('暂时无法读取引用。',button('重试',load),button('显示入口源码',editEntry))
      }
    }

    mounted.set(root,{load,dispose(){active.abort(); observer.disconnect()}})
    void load()
    return root
  }

  destroy(dom:HTMLElement) {
    mounted.get(dom)?.dispose()
    mounted.delete(dom)
  }
}
