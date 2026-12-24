import { Compartment, EditorState, Prec } from '@codemirror/state'
import { EditorView, keymap, lineNumbers, placeholder } from '@codemirror/view'
import { defaultKeymap, history, historyKeymap, indentWithTab, isolateHistory, redo, undo } from '@codemirror/commands'
import { HighlightStyle, syntaxHighlighting, syntaxTree } from '@codemirror/language'
import { markdown } from '@codemirror/lang-markdown'
import { GFM } from '@lezer/markdown'
import { tags } from '@lezer/highlight'
import { openSearchPanel, search, searchKeymap } from '@codemirror/search'
import { imageTypes, liveCursor, liveMarkdown, mathSyntax, paragraphSpacing } from './live'
import { knowledgeMargin, pagePointState } from './knowledgeMargin'
import { searchHighlight } from './searchNavigation'
import type { DocumentState } from './desktop/document'
import type { Asset } from './session'
import type { PointNavigation } from './embeds'

export type Tool = 'undo'|'redo'|'find'|'h1'|'h2'|'bold'|'italic'|'code'|'quote'|'list'|'math'|'link'|'table'|'block'
export type Heading = { text: string, level: number, line: number }

function link(title:string,url:string,embed:boolean) {
  const label = title.replace(/[\\[\]`*_~<>&$|]/g, '\\$&')
  return `[${label}](${url}${embed ? ' "mc:embed"' : ''})`
}

export function pageLink(id: string, title: string, anchor?: string, embed = false) {
  return link(title,id+'.md'+(anchor ? '#mc-'+anchor : ''),embed)
}

export function pointLink(from:string,to:string,title:string,embed:boolean) {
  return link(title,'mc:'+from+'/'+to,embed)
}

export function outline(text: string) {
  const headings: Heading[] = []
  let fence = ''
  for (const [index, line] of text.split('\n').entries()) {
    if (fence) {
      if (line.trim().startsWith(fence) && !line.trim().slice(fence.length).replace(/[`~]/g, '')) fence = ''
      continue
    }
    const mark = /^ {0,3}(`{3,}|~{3,}|\$\$\s*$)/.exec(line)
    if (mark) {
      fence = mark[1].trim()
      continue
    }
    const title = /^ {0,3}(#{1,6})\s+(.+?)\s*$/.exec(line)
    if (title) headings.push({ line: index + 1, level: title[1].length, text: title[2].replace(/\s+#+$/, '') })
  }
  return headings
}

const highlights = syntaxHighlighting(HighlightStyle.define([
  { tag: tags.heading, color: '#245dc2', fontWeight: '600' },
  { tag: tags.strong, fontWeight: 'bold' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.link, color: '#2c60c6' },
  { tag: tags.monospace, color: '#765199' },
  { tag: tags.meta, color: '#77849a' },
  { tag: tags.comment, color: '#7c8796' },
]))
const translated = EditorState.phrases.of({
  Find: '查找', Replace: '替换', next: '下一个', previous: '上一个', all: '全部',
  'match case': '区分大小写', regexp: '正则', 'by word': '整词',
  replace: '替换', 'replace all': '全部替换', close: '关闭', 'Go to line': '跳到行',
})

type EditorDocument = Pick<DocumentState, 'text' | 'assets' | 'edit'>

function format(view: EditorView, action: Tool) {
  const state = view.state
  const {from, to} = state.selection.main
  const chosen = state.sliceDoc(from, to)
  if (action === 'undo') return undo(view)
  if (action === 'redo') return redo(view)
  if (action === 'find') return openSearchPanel(view)

  const prefix = {h1:'# ', h2:'## ', quote:'> ', list:'- '}
  if (action in prefix) {
    const marker = prefix[action as keyof typeof prefix]
    const line = state.doc.lineAt(from)
    const end = state.doc.lineAt(to > from ? to - 1 : to)
    const changes = []
    for (let n = line.number; n <= end.number; n++) {
      const current = state.doc.line(n)
      const remove = current.text.startsWith(marker)
      const old = remove ? marker : marker.startsWith('#') ? /^#{1,6} /.exec(current.text)?.[0] : ''
      changes.push({from: current.from, to: current.from + (old?.length ?? 0), insert: remove ? '' : marker})
    }
    const description = state.changes(changes)
    view.dispatch({changes:description, selection:state.selection.map(description,1),
      userEvent: 'input.format', scrollIntoView: true})
    return true
  }
  const surround: Partial<Record<Tool,[string,string,string]>> = {
    bold: ['**','粗体','**'], italic: ['*','斜体','*'], code: ['`','代码','`'],
    math: ['$', 'x^2', '$'], link: ['[', '链接文字', '](https://)'],
    block: ['```\n','代码','\n```'], table:['| ','列一',' | 列二 |\n| --- | --- |\n| 内容 | 内容 |'],
  }
  const [left, fallback, right] = surround[action]!
  const block = action === 'table' || action === 'block'
  const before = block && from !== state.doc.lineAt(from).from ? '\n\n' : ''
  const after = block ? '\n\n' : ''
  // Adjacent asterisks alone might be part of **bold** or literal code.
  const wrapType: Partial<Record<Tool,string>> = {
    bold:'StrongEmphasis', italic:'Emphasis', code:'InlineCode', math:'InlineMath',
  }
  const node = syntaxTree(state).resolve(from,1)
  const toggle = chosen.length > 0 && node.name === wrapType[action]
    && node.from === from - left.length && node.to === to + right.length
  const inner = chosen || fallback
  const anchor = toggle ? from - left.length : from + before.length + left.length
  view.dispatch({
    changes: toggle
      ? {from: anchor, to: to + right.length, insert: chosen}
      : {from, to, insert: before + left + inner + right + after},
    selection: {anchor, head: anchor + (toggle ? chosen.length : inner.length)},
    userEvent: 'input.format', scrollIntoView: true,
  })
  return true
}

export function createEditor(parent: HTMLElement, s: EditorDocument, paragraphGap:number,
    changed: (view: EditorView, textChanged: boolean) => void, warn: (msg: string) => void,
    openPage: (id:string, anchor?:string) => void, repair: (id:string, anchor:string) => void,
    pickReference: () => void, confirm:(message:string)=>Promise<boolean>, points:PointNavigation) {
  const mode = new Compartment()
  const spacing = new Compartment()
  let inserted: Asset | undefined
  const live = [knowledgeMargin,liveMarkdown(name => inserted?.name === name ? inserted.data : s.assets.find(a => a.name === name)?.data,
    openPage, repair, warn, confirm, points)]
  const display = (raw: boolean) => raw ? [lineNumbers(), EditorView.editorAttributes.of({class:'raw'})] : live
  let destroyed = false

  async function insertImage(file: File) {
    const extension = Object.keys(imageTypes).find(key => imageTypes[key] === file.type)
    if (!extension || file.size === 0 || file.size > 8 * 1024 * 1024) {
      warn('请选择不超过 8 MB 的 PNG、JPEG、WebP 或 GIF 图片。')
      return
    }
    const before = view.state
    const bytes = new Uint8Array(await file.arrayBuffer())
    const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))
    const name = Array.from(digest, x => x.toString(16).padStart(2,'0')).join('') + '.' + extension
    let binary = ''
    for (let i = 0; i < bytes.length; i += 32768) {
      binary += String.fromCharCode(...bytes.subarray(i, i + 32768))
    }
    if (destroyed || view.state.doc !== before.doc || !view.state.selection.eq(before.selection)) {
      warn('图片处理期间光标已移动，请重新插入。')
      return
    }
    const {from, to} = view.state.selection.main
    const alt = file.name.replace(/\.[^.]+$/, '').replace(/[\[\]\r\n\\]/g,'') || '图片'
    const text = (from === before.doc.lineAt(from).from ? '' : '\n\n') + '![' + alt + '](assets/' + name + ')\n\n'
    inserted = {name, data: btoa(binary)}
    try {
      view.dispatch({changes:{from,to,insert:text}, selection:{anchor:from + text.length}, scrollIntoView:true, userEvent:'input.paste'})
    } finally {
      inserted = undefined
    }
  }

  const view: EditorView = new EditorView({
    parent, doc:s.text,
    extensions:[
      translated, history(), markdown({extensions:[GFM,mathSyntax]}), highlights,
      pagePointState, spacing.of(paragraphSpacing.of(paragraphGap)), mode.of(live),
      search({top:true}), searchHighlight, EditorView.lineWrapping, placeholder('在这里开始书写…'),
      EditorView.contentAttributes.of({'aria-label':'笔记正文', spellcheck:'false'}),
      Prec.highest(EditorView.domEventHandlers({
        keydown(event, view) {
          // Some layouts report a lowercase z even with Shift. Do not let
          // the editor interpret redo as another undo when both are possible.
          if (!event.isComposing && !event.altKey && (event.ctrlKey || event.metaKey)
              && event.shiftKey && event.key.toLowerCase()==='z') {
            redo(view)
            return true
          }
          return false
        },
      })),
      EditorView.domEventHandlers({
        paste(event) {
          const image = Array.from(event.clipboardData?.files ?? []).find(f => f.type.startsWith('image/'))
          if (!image) return false
          event.preventDefault()
          void insertImage(image).catch(()=>warn('读取剪贴板图片失败。'))
          return true
        },
      }),
      keymap.of([
        {key:'Mod-b',run:v=>format(v,'bold')}, {key:'Mod-i',run:v=>format(v,'italic')},
        ...searchKeymap, ...historyKeymap, ...defaultKeymap, indentWithTab,
      ]),
      EditorView.updateListener.of(update => {
        if (update.docChanged) {
          const {doc, selection} = update.state
          s.edit(doc,update.changes,inserted)
          const at = selection.main.head
          if (at >= 2 && selection.main.empty && doc.sliceString(at-2,at)==='[['
              && update.transactions.some(tr=>tr.isUserEvent('input.type')) && !update.view.composing) {
            const node = syntaxTree(update.state).resolveInner(at-1,-1)
            if (!node.name.includes('Code') && !node.name.includes('Math')) {
              queueMicrotask(() => {
                if (!destroyed && view.hasFocus && view.state.doc===doc && view.state.selection.eq(selection)) pickReference()
              })
            }
          }
        }
        if (update.docChanged || update.selectionSet || update.viewportChanged) changed(update.view,update.docChanged)
      }),
    ],
  })
  if (view.state.doc.lines > 1 && /^(?:# |!\[)/.test(view.state.doc.line(1).text)) {
    view.dispatch({selection:{anchor:view.state.doc.line(2).from}})
  }
  return {
    view, insertImage,
    focus() {
      const restoring = !view.hasFocus
      view.focus()
      // When a hidden tab regains focus Chromium may put the DOM caret at
      // zero while CodeMirror still caches its old position. A jump to that
      // same position won't write the caret before the next selectionchange.
      const {main, ranges} = view.state.selection
      if (!restoring || !view.hasFocus || view.compositionStarted || ranges.length !== 1 || !main.empty || !main.head) return
      const sel = view.dom.ownerDocument.getSelection()
      if (!sel?.isCollapsed || !sel.anchorNode || !view.contentDOM.contains(sel.anchorNode) ||
          view.posAtDOM(sel.anchorNode, sel.anchorOffset) !== 0) return
      if (!view.visibleRanges.some(r => r.from <= main.head && main.head <= r.to)) return
      const {node, offset} = view.domAtPos(main.head)
      sel.collapse(node, offset)
    },
    canCite() {
      const at=view.state.selection.main.head
      const tree=syntaxTree(view.state)
      if (at>tree.length) return false
      for (let node=tree.resolveInner(at,-1);node.parent;node=node.parent) {
        if (node.name==='FencedCode' || node.name==='CodeBlock' || node.name==='UnclosedMath') return false
        // Inside a link, comment, or inline literal, Markdown can swallow the
        // new marker. At the right edge it is safe to append a separate link.
        if (at<node.to && /Code|Math|Image|Link|URL|HTML|Comment|Autolink/.test(node.name)) return false
      }
      return true
    },
    measure(gap:number) {
      if (gap!==paragraphGap) {
        paragraphGap=gap
        view.dispatch({effects:spacing.reconfigure(paragraphSpacing.of(gap))})
      }
      view.requestMeasure()
    },
    insertLink(markdown:string, embed=false, trigger=false) {
      const { head } = view.state.selection.main
      // A preceding "!" or backslash could turn the link into an image or literal text.
      const from = trigger ? head - 2 : head
      const previous = from ? view.state.sliceDoc(from - 1, from) : ''
      const insert = embed
        ? (view.state.doc.lineAt(from).from === from ? '' : '\n\n') + markdown + '\n\n'
        : (/[!\\]/.test(previous) ? ' ' : '') + markdown
      view.dispatch({
        changes: { from, to: head, insert }, selection: { anchor: from + insert.length },
        userEvent: 'input.pageLink', annotations: isolateHistory.of('full'), scrollIntoView: true,
      })
      view.focus()
    },
    run(action: Tool) {
      view.focus()
      format(view, action)
    },
    setSource(raw:boolean) {
      const scroll = view.scrollSnapshot()
      view.dispatch({effects:[mode.reconfigure(display(raw)),scroll], selection:raw ? undefined : liveCursor(view.state)})
      view.focus()
    },
    jump(line:number) {
      const pos=view.state.doc.line(Math.min(line,view.state.doc.lines)).from
      view.dispatch({selection:{anchor:pos},effects:EditorView.scrollIntoView(pos,{y:'start',yMargin:32})})
      view.focus()
    },
    destroy(){ destroyed=true; view.destroy() },
  }
}
