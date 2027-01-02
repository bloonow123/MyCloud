import { Compartment, EditorState, Prec, type Extension, type Text } from '@codemirror/state'
import { EditorView, keymap, lineNumbers, placeholder } from '@codemirror/view'
import { defaultKeymap, history, historyKeymap, indentWithTab, insertNewline, isolateHistory, redo, undo } from '@codemirror/commands'
import { ensureSyntaxTree, HighlightStyle, syntaxHighlighting, syntaxTree } from '@codemirror/language'
import { markdown, markdownKeymap } from '@codemirror/lang-markdown'
import { GFM } from '@lezer/markdown'
import type { SyntaxNode } from '@lezer/common'
import { tags } from '@lezer/highlight'
import { closeSearchPanel, openSearchPanel, search, searchKeymap } from '@codemirror/search'
import { cppLanguage } from '@codemirror/lang-cpp'
import { pythonLanguage } from '@codemirror/lang-python'
import { rustLanguage } from '@codemirror/lang-rust'
import { javascriptLanguage, typescriptLanguage } from '@codemirror/lang-javascript'
import { liveCursor, liveMarkdown, mathSyntax, paragraphSpacing, linkNavigation, refreshImages, type LinkActions } from './live'
import { knowledgeMargin } from './knowledgeMargin'
import { collectPoint, copyReferences, pasteReferences, structureState, outlineUpdates, type Heading, type LocalPoint } from './editorStructure'
import { editorText } from './editorText'

export type { Heading, LocalPoint }
export const modeLabels = {live:'即时渲染',raw:'源码显示',read:'阅读'} as const
export type Mode = keyof typeof modeLabels
export type Tool = 'undo'|'redo'|'find'|'body'|'h1'|'h2'|'h3'|'bold'|'italic'|'code'|'quote'|'list'|'math'|'link'|'table'|'block'
export type ClipboardAction = 'copy'|'cut'|'paste'|'delete'
export type EditorOptions = LinkActions & {
  text:string
  path:()=>string
  library:string
  gap:number
  mode?:Mode
  changed:(view:EditorView,textChanged:boolean)=>void
  structure:(headings:Heading[],points:LocalPoint[])=>void
  warn:(message:string)=>void
  modeChanged?:(mode:Mode)=>void
  writeImage:(file:File)=>Promise<string>
  pasteFrom?:(sourcePath:string,markdown:string)=>Promise<string>
  pickReference?:()=>void
}
export type NoteEditor = ReturnType<typeof createEditor>

const languages=new Map([
  ['cpp',cppLanguage],['c++',cppLanguage],['c',cppLanguage],
  ['python',pythonLanguage],['py',pythonLanguage],
  ['rust',rustLanguage],['rs',rustLanguage],
  ['javascript',javascriptLanguage],['js',javascriptLanguage],
  ['typescript',typescriptLanguage],['ts',typescriptLanguage],
])

const highlights = syntaxHighlighting(HighlightStyle.define([
  { tag: tags.heading, color: '#245dc2', fontWeight: '600' },
  { tag: tags.strong, fontWeight: 'bold' },
  { tag: tags.emphasis, fontStyle: 'italic' },
  { tag: tags.link, color: '#2c60c6' },
  { tag: tags.monospace, color: '#765199' },
  { tag: tags.meta, color: '#77849a' },
  { tag: tags.comment, color: '#7c8796', fontStyle: 'italic' },
  { tag: [tags.keyword,tags.bool,tags.null], color:'#774286' },
  { tag: [tags.number,tags.string,tags.regexp], color:'#a44d32' },
  { tag: [tags.typeName,tags.className], color:'#206d70' },
  { tag: [tags.function(tags.variableName),tags.function(tags.propertyName)], color:'#32598a' },
]))
const translated = EditorState.phrases.of({
  Find: '查找', Replace: '替换', next: '下一个', previous: '上一个', all: '全部',
  'match case': '区分大小写', regexp: '正则', 'by word': '整词',
  replace: '替换', 'replace all': '全部替换', close: '关闭', 'Go to line': '跳到行',
})

function format(view: EditorView, action: Tool) {
  const state = view.state
  if (state.readOnly && action!=='find') return false
  const {from, to} = state.selection.main
  const chosen = state.sliceDoc(from, to)
  if (action === 'undo') return undo(view)
  if (action === 'redo') return redo(view)
  if (action === 'find') return openSearchPanel(view)

  const prefix = {body:'',h1:'# ', h2:'## ',h3:'### ',quote:'> ',list:'- '}
  if (action in prefix) {
    const marker = prefix[action as keyof typeof prefix]
    const line = state.doc.lineAt(from)
    const end = state.doc.lineAt(to > from ? to - 1 : to)
    const changes = []
    for (let n = line.number; n <= end.number; n++) {
      const current = state.doc.line(n)
      const remove = marker!=='' && current.text.startsWith(marker)
      const old = action==='body' ? /^(?:#{1,6}|>|[-*+]|\d+[.)])\s+/.exec(current.text)?.[0]
        : remove ? marker : marker.startsWith('#') ? /^#{1,6} /.exec(current.text)?.[0] : ''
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

// Clipboard provenance is meaningful only inside this running instance. Put an
// opaque handle on the clipboard, not an absolute path or persistent identity.
const originType='application/x-mycloud-source'
let copied:{token:string;library:string;path:string;text:string;references:ReturnType<typeof copyReferences>}|undefined

// A fragment cut from a code or math example is not a standalone Markdown
// document. Only send it to the path rewriter when both boundaries are safe.
// Entire fenced examples keep their delimiters for the Markdown parser.
function rebaseTree(state:EditorState) {
  const {main,ranges}=state.selection
  if (ranges.length!==1) return false
  // Two adjacent delimiters become an inline span only after pasting.
  if (main.from && main.to<state.doc.length) {
    const left=state.sliceDoc(main.from-1,main.from)
    if ((left==='`' || left==='$') && left===state.sliceDoc(main.to,main.to+1)) return false
  }
  const tree=ensureSyntaxTree(state,state.doc.lineAt(main.to).to,8)
  if (!tree) return null
  for (const side of [1,-1] as const) {
    const pos=side===1?main.from:main.to
    // Stay in the Markdown tree, not the nested language of a code block.
    for (let node:SyntaxNode|null=tree.resolve(pos,side);node;node=node.parent) {
      if (node.name==='CodeBlock' || node.name==='UnclosedMath') return false
      if (node.name==='FencedCode' && (node.lastChild?.name!=='CodeMark' || node.lastChild.from===node.from)) return false
      if (node.from<pos && pos<node.to &&
          /^(FencedCode|InlineCode|InlineMath|DisplayMath|CommentBlock|Comment|HTMLBlock)$/.test(node.name)) return false
    }
  }
  return tree
}

export function createEditor(parent:HTMLElement, opts:EditorOptions) {
  const display=new Compartment(), spacing=new Compartment()
  const live=[knowledgeMargin,liveMarkdown(opts)]
  let current=opts.mode ?? 'live'
  let gap=opts.gap
  let source=editorText(opts.text)
  let destroyed=false

  function presentation(mode:Mode):Extension {
    if (mode==='raw') return [
      lineNumbers(),EditorView.editorAttributes.of({class:'raw'}),
      // The default indent command also strips spaces adjacent to the cursor.
      keymap.of([{key:'Enter',run:insertNewline,shift:insertNewline}]),
    ]
    if (mode==='live') return [live,keymap.of(markdownKeymap)]
    return [
      live,EditorState.readOnly.of(true),EditorView.editable.of(false),
      EditorView.contentAttributes.of({tabindex:'0','aria-readonly':'true'}),
      EditorView.editorAttributes.of({class:'reading'}),
      // Reject edits as a whole: filtering only changes still moves the selection.
      EditorState.transactionFilter.of(tr=>tr.docChanged ? [] : tr),
    ]
  }

  function setMode(mode:Mode) {
    if (mode===current) return
    if (current==='read' || mode==='read') closeSearchPanel(view)
    const selection=mode==='live' ? liveCursor(view.state) : undefined
    current=mode
    view.dispatch({effects:[display.reconfigure(presentation(mode)),view.scrollSnapshot()],selection})
    opts.modeChanged?.(mode)
    view.focus()
  }

  function report(e:unknown) {
    if (!destroyed) opts.warn(e instanceof Error ? e.message : String(e))
  }
  function samePosition(before:EditorState,path:string) {
    if (destroyed) return false
    if (view.dom.hidden || view.compositionStarted || view.state.readOnly || view.state.doc!==before.doc ||
        !view.state.selection.eq(before.selection) || opts.path()!==path) {
      opts.warn('处理期间正文、位置或模式已改变，请重新插入。')
      return false
    }
    return true
  }
  async function insertImage(file:File) {
    if (view.state.readOnly || view.compositionStarted) return
    const before=view.state, path=opts.path()
    try {
      const url=await opts.writeImage(file)
      if (!samePosition(before,path)) return
      const {from,to}=before.selection.main
      const alt=file.name.replace(/\.[^.]+$/,'').replace(/[\[\]\\\r\n]/g,'')||'图片'
      const dest=/[\s()]/.test(url)?'<'+url+'>':url
      const text=(from===before.doc.lineAt(from).from?'':'\n\n')+'!['+alt+']('+dest+')\n\n'
      view.dispatch({changes:{from,to,insert:text},selection:{anchor:from+text.length},
        scrollIntoView:true,userEvent:'input.paste',annotations:isolateHistory.of('full')})
      view.focus()
    } catch (e) { report(e) }
  }

  function copy(event:ClipboardEvent,v:EditorView) {
    const {state}=v, {main,ranges}=state.selection
    const data=event.clipboardData
    if (main.empty || ranges.length!==1 || !data || v.compositionStarted) return false
    if (!crypto.randomUUID) return false
    const text=state.sliceDoc(main.from,main.to)
    data.clearData()
    data.setData('text/plain',text)
    copied=undefined
    const tree=text.includes(']') && rebaseTree(state)
    if (tree!==false) {
      const token=crypto.randomUUID()
      data.setData(originType,token)
      // WebView2's async clipboard reader cannot see the event's private
      // MIME type. Mirror only the opaque handle and literal, escaped text.
      const span=document.createElement('span')
      span.dataset.mycloud=token
      span.style.whiteSpace='pre-wrap'
      span.textContent=text
      data.setData('text/html',span.outerHTML)
      copied={token,library:opts.library,path:opts.path(),text,references:tree && copyReferences(state,tree)}
    }
    if (event.type==='cut' && !state.readOnly) {
      v.dispatch({changes:{from:main.from,to:main.to},scrollIntoView:true,userEvent:'delete.cut'})
    }
    return true
  }
  function paste(event:ClipboardEvent,v:EditorView) {
    const data=event.clipboardData
    if (!data || v.state.readOnly || v.compositionStarted) return false
    const image=Array.from(data.files).find(f=>f.type.startsWith('image/'))
    if (image) {
      void insertImage(image)
      return true
    }
    return pasteSource(v,data.getData('text/plain').replace(/\r\n?/g,'\n'),data.getData(originType))
  }
  function pasteSource(v:EditorView,text:string,token:string) {
    const path=opts.path(),origin=copied
    if (!opts.pasteFrom || !origin || origin.library!==opts.library || origin.path===path ||
        token!==origin.token || text!==origin.text) return false
    const before=v.state
    const tree=rebaseTree(before)
    if (tree===false) return false
    function insert(markdown:string,warning?:string) {
      if (!samePosition(before,path)) return
      v.dispatch(before.replaceSelection(markdown),{scrollIntoView:true,userEvent:'input.paste',annotations:isolateHistory.of('full')})
      if (warning) opts.warn(warning)
    }
    const prepared=tree && origin.references && pasteReferences(before,text,origin.references)
    if (prepared==null) {
      insert(text,'已按原文粘贴，无法确认引用定义或范围，请核对链接和图片。')
      return true
    }
    void opts.pasteFrom(origin.path,prepared).then(
      markdown=>insert(markdown),
      error=>insert(text,'已按原文粘贴，未自动调整路径，请核对链接和图片。'+(error instanceof Error?error.message:String(error))),
    ).catch(report)
    return true
  }

  async function clipboard(action:ClipboardAction) {
    const before=view.state,path=opts.path()
    if (view.compositionStarted || (before.readOnly && action!=='copy')) return
    view.focus()
    if (action!=='paste') {
      if (before.selection.main.empty) return
      // Use the same copy event as Ctrl+C. Do not erase on a failed cut.
      if (action!=='delete' && !document.execCommand('copy')) {
        opts.warn('未能写入剪贴板，请使用 Ctrl+C。')
        return
      }
      if (action!=='copy' && samePosition(before,path)) {
        view.dispatch(before.replaceSelection(''),{scrollIntoView:true,userEvent:action==='cut'?'delete.cut':'delete'})
      }
      return
    }
    try {
      const [item]=await navigator.clipboard.read()
      if(!item)return
      const image=item.types.find(type=>type.startsWith('image/'))
      if(image){
        const blob=await item.getType(image)
        if(samePosition(before,path))await insertImage(new File([blob],'图片.'+image.slice(6),{type:image}))
        return
      }
      if(!item.types.includes('text/plain'))return
      const text=(await (await item.getType('text/plain')).text()).replace(/\r\n?/g,'\n')
      if(!text)return
      const origin=copied
      let token=''
      if(origin?.text===text && item.types.includes('text/html')){
        const html=await (await item.getType('text/html')).text()
        if(html.includes('data-mycloud="'+origin.token+'"'))token=origin.token
      }
      if(!samePosition(before,path)||pasteSource(view,text,token))return
      view.dispatch(before.replaceSelection(text),{scrollIntoView:true,userEvent:'input.paste',annotations:isolateHistory.of('full')})
    }catch{
      if(!destroyed)opts.warn('无法读取剪贴板，请在正文中按 Ctrl+V 粘贴。')
    }
  }

  const keys=Prec.highest(EditorView.domEventHandlers({
    paste,copy,cut:copy,
    keydown(event,v) {
      if (event.isComposing || v.compositionStarted || event.altKey || !(event.ctrlKey||event.metaKey)) return false
      if (!event.shiftKey && event.key==='/') {
        setMode(current==='raw'?'live':'raw')
        return true
      }
      // Some layouts report lowercase z even with Shift.
      if (event.shiftKey && event.key.toLowerCase()==='z') {
        if (!v.state.readOnly) redo(v)
        return true
      }
      return false
    },
  }))

  const language=markdown({
    extensions:[GFM,mathSyntax],
    addKeymap:false,pasteURLAsLink:false,completeHTMLTags:false,
    codeLanguages:info=>languages.get(info.trim().split(/\s+/,1)[0].toLowerCase()) ?? null,
  })
  const digits=EditorView.editorAttributes.of(v=>({
    style:'--margin-digits:'+Math.max(3,String(v.state.doc.lines).length),
  }))
  const updates=EditorView.updateListener.of(update=>{
    if (update.docChanged && opts.pickReference) {
      const {doc,selection}=update.state
      const at=selection.main.head
      if (at>=2 && selection.main.empty && doc.sliceString(at-2,at)==='[[' &&
          update.transactions.some(tr=>tr.isUserEvent('input.type')) && !update.view.composing) {
        const node=syntaxTree(update.state).resolve(at-1,-1)
        if (!/Code|Math/.test(node.name)) {
          queueMicrotask(()=>{
            if (!destroyed && view.hasFocus && view.state.doc===doc && view.state.selection.eq(selection)) opts.pickReference?.()
          })
        }
      }
    }
    if (update.docChanged || update.selectionSet || update.viewportChanged) opts.changed(update.view,update.docChanged)
  })

  function buildState(doc:Text, selection?:{anchor:number;head?:number}) {
    const state=EditorState.create({doc,selection,extensions:[
      translated,digits,history(),source.extensions,language,highlights,structureState,outlineUpdates(opts.structure),
      spacing.of(paragraphSpacing.of(gap)),display.of(presentation(current)),linkNavigation(opts),
      search({top:true}),EditorView.lineWrapping,placeholder('在这里开始书写…'),
      EditorView.contentAttributes.of({'aria-label':'笔记正文',spellcheck:'false'}),keys,
      keymap.of([
        {key:'Mod-b',run:v=>format(v,'bold')},{key:'Mod-i',run:v=>format(v,'italic')},
        ...searchKeymap,...historyKeymap,...defaultKeymap.filter(k=>k.key!=='Mod-/'),indentWithTab,
      ]),
      updates,
    ]})
    // Initial selections and reloads bypass the live transaction filter.
    // A document starting with a table must not accept input before its pipe.
    const cursor=current==='live' ? liveCursor(state) : undefined
    return cursor ? state.update({selection:cursor}).state : state
  }

  const initial=source.doc
  const start=initial.lines>1 && /^(?:# |!\[)/.test(initial.line(1).text) ? initial.line(2).from : 0
  const view=new EditorView({parent,state:buildState(initial,{anchor:start})})
  return {
    view,insertImage,setMode,clipboard,
    text:()=>source.serialize(view.state),
    isDirty:()=>source.dirty(view.state),
    markSaved:(text:string)=>source.markSaved(text),
    refreshImages:()=>refreshImages(view),
    collect:(name:string)=>collectPoint(view,name,opts.warn),
    reload(text:string) {
      const {doc,selection}=view.state
      const top=view.scrollDOM.scrollTop, left=view.scrollDOM.scrollLeft
      const focused=view.hasFocus
      source=editorText(text)
      const remap=(pos:number)=>{
        const old=doc.lineAt(pos)
        const line=source.doc.line(Math.min(old.number,source.doc.lines))
        return Math.min(line.from+pos-old.from,line.to)
      }
      view.setState(buildState(source.doc,{anchor:remap(selection.main.anchor),head:remap(selection.main.head)}))
      view.scrollDOM.scrollTo(left,top)
      if (focused) view.focus()
      opts.changed(view,false)
    },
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
    measure(value:number) {
      if (gap!==value) {
        gap=value
        view.dispatch({effects:spacing.reconfigure(paragraphSpacing.of(gap))})
      }
      view.requestMeasure()
    },
    insertLink(markdown:string) {
      if (view.state.readOnly || view.compositionStarted) return
      const {from,to}=view.state.selection.main
      const trigger=from===to && from>=2 && view.state.sliceDoc(from-2,from)==='[['
      const at=trigger?from-2:from
      const before=at?view.state.sliceDoc(at-1,at):''
      const insert=/[!\\]/.test(before)?' '+markdown:markdown
      view.dispatch({
        changes:{from:at,to,insert},selection:{anchor:at+insert.length},
        annotations:isolateHistory.of('full'),userEvent:'input.link',scrollIntoView:true,
      })
      view.focus()
    },
    run(action:Tool) {
      view.focus()
      format(view,action)
    },
    jump(line:number,column=1,length=0) {
      const doc=view.state.doc
      const row=doc.line(Math.max(1,Math.min(line,doc.lines)))
      const anchor=Math.max(row.from,Math.min(row.from+column-1,row.to))
      const head=Math.min(doc.length,anchor+Math.max(0,length))
      view.dispatch({selection:{anchor,head},effects:EditorView.scrollIntoView(anchor,{y:'start',yMargin:32})})
      view.focus()
    },
    destroy() { destroyed=true; view.destroy() },
  }
}
