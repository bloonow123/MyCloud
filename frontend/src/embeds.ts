import { isolateHistory } from '@codemirror/commands'
import { EditorView, WidgetType } from '@codemirror/view'
import { account, authorized } from './access'
import { desktopCall, desktopLibrary } from './desktop/api'

export type OpenPage = (id: string, anchor?: string) => void
export type EmbedActions = {
  open: OpenPage
  confirm: (message:string) => boolean | Promise<boolean>
  repair: (id: string, anchor: string) => void
  warn: (message: string) => void
  render: (root: HTMLElement, text: string, open: OpenPage) => void
}

const states = {
  ok: '', missing: '来源或范围已失效', unresolved: '引用范围待定位',
  cycle: '循环引用，已停止展开', limit: '内容过多，已停止展开', incomplete: '内容不完整，暂不能转为正文',
}
type Source = {
  library: string
  id: string
  title: string
  anchor: string | null
  start: number | null
  end: number | null
  state: keyof typeof states
  token: string | null
  parts: ({text:string}|{embed:Source})[]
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
              readonly actions:EmbedActions) { super() }

  eq(other:Embed) {
    return this.raw === other.raw
  }

  toDOM(view:EditorView) {
    const { id, anchor, raw, actions } = this
    const root = document.createElement('div')
    root.className = 'mc-embed'
    root.contentEditable = 'false'
    root.dataset.id = id
    if (anchor) root.dataset.anchor = anchor
    const endpoint = '/api/references/' + id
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
      const csrf = account.value?.csrf
      const request = active
      if (!row || !source.token || (!csrf && !desktopLibrary.value)) return
      if (!await actions.confirm('将当前引用和其中的嵌入转为独立正文？只修改本机草稿，之后不再跟随来源。') ||
          request.signal.aborted || view.state.doc!==before || entry()?.from!==row.from) return
      btn.disabled = true
      try {
        const result = desktopLibrary.value ? null : await authorized(endpoint + '/detach', {
          method:'POST', headers:{'Content-Type':'application/json'},
          body:JSON.stringify({library:source.library,anchor,token:source.token}),
          signal:AbortSignal.any([request.signal,AbortSignal.timeout(15000)]),
        })
        const data = result ? await result.json() : await desktopCall(source.library,'detach',{id,anchor,token:source.token})
        if (request.signal.aborted || csrf !== account.value?.csrf) return
        if (result && !result.ok || data.library !== source.library || typeof data.text !== 'string' || !data.text.trim()) {
          actions.warn(data.error || '未能核实完整内容，已保留引用入口。')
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
      } catch {
        if (!request.signal.aborted) actions.warn('未能核实来源，已保留引用入口。')
      } finally {
        if (!request.signal.aborted) btn.disabled = false
      }
    }

    function node(source:Source, top:boolean):HTMLElement {
      const panel = document.createElement('details')
      panel.className = 'mc-embed-node'
      panel.dataset.id = source.id
      panel.dataset.state = source.state
      panel.open = true
      const heading = document.createElement('summary')
      const title = button(source.title, ()=>actions.open(source.id,source.anchor ?? undefined))
      title.className = 'mc-embed-source'
      title.title = title.ariaLabel = '打开来源：' + source.title
      const label = document.createElement('span')
      label.textContent = !source.anchor ? '整页' : source.start === null ? '片段'
        : source.start + 1 === source.end ? '第 '+source.end+' 行' : '第 '+(source.start+1)+'–'+source.end+' 行'
      heading.append('引用', title, label)
      if (source.anchor && (source.state === 'missing' || source.state === 'unresolved')) {
        heading.append(button('重新定位',()=>actions.repair(source.id,source.anchor!)))
      }
      if (top) {
        const convert = button('转为正文',()=>void detach(source,convert))
        convert.className = 'mc-embed-detach'
        convert.disabled = !source.token || source.state !== 'ok'
        heading.append(button('显示入口源码',editEntry),convert)
      }
      const body = document.createElement('div')
      body.className = 'mc-embed-body'
      if (source.state !== 'ok') {
        const issue = document.createElement('div')
        issue.className = 'mc-embed-issue'
        issue.textContent = states[source.state]
        body.append(issue)
      }
      for (const part of source.parts) {
        if ('embed' in part) body.append(node(part.embed,false))
        else actions.render(body,part.text,actions.open)
      }
      panel.append(heading,body)
      return panel
    }

    async function load() {
      active?.abort()
      const request = active = new AbortController()
      const session = account.value
      const library=desktopLibrary.value || session?.library
      if (!library) return
      const previous = root.querySelector('details')
      if (previous) {
        // Keep the block height stable while fetching the new source version.
        const convert = previous.querySelector<HTMLButtonElement>('.mc-embed-detach')
        if (convert) convert.disabled = true
      } else root.textContent = '正在读取引用…'
      try {
        const result = desktopLibrary.value ? null : await authorized(endpoint + (anchor ? '?anchor='+anchor : ''), {
          signal:AbortSignal.any([request.signal,AbortSignal.timeout(15000)]),
        })
        if (result && !result.ok) throw new Error()
        const data:Source = result ? await result.json() : await desktopCall(library,'preview',{id,anchor})
        if (request.signal.aborted || account.value?.csrf !== session?.csrf) return
        if (data.library !== library || data.id !== id || data.anchor !== anchor) throw new Error()
        const tree = node(data,true)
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
