<script setup lang="ts">
import { computed, nextTick, onDeactivated, ref, shallowRef, useId, watch } from 'vue'
import { ArrowLeft, FileText, Link2, PanelsTopLeft, Search, X } from '@lucide/vue'
import { desktopCall, desktopLibrary } from './desktop/api'
import { pageLink } from './editor'
import { usePickerKeys } from './pickerKeys'
import type { PageTreeState } from './tree'
import type { Binding } from './points'

type Choice = { kind:'section'|'element'; label:string; start:number; end:number }
type Source = { id:string; revision:number; choices:Choice[]; text:string }
type Anchor = { id:string; anchor:string; revision:number; start:number; end:number; state:string }
type Intent = { mode:'insert'; accept:(markdown:string,embed:boolean)=>void } | { mode:'copy'; id:string; start:number; end:number; revision:number }
  | { mode:'repair'; id:string; anchor:string }
  | { mode:'evidence'; current?:Binding; accept:(binding:Binding)=>void }
const props = defineProps<{tree:Pick<PageTreeState,'notes'|'byId'|'path'>}>()
const emit = defineEmits<{active:[value:boolean]; registered:[]; repaired:[]; copied:[]}>()
const modal = ref<HTMLDialogElement>()
const input = ref<HTMLInputElement>()
const listId = useId()
const intent = shallowRef<Intent>()
const page = shallowRef<Source>()
const filter = ref('')
const embed = ref(false)
const busy = ref(false)
const loading = ref(false)
const error = ref('')
const clipboard = ref('')
const kind = ref<'page'|'range'|'section'|'element'>('page')
const choice = ref(0)
const first = ref(1)
const last = ref(1)
let request = 0
let anchorId = ''

const canChoose = computed(()=>intent.value?.mode==='insert' || intent.value?.mode==='evidence')
const pages = computed(()=>{
  const term = filter.value.trim().toLowerCase()
  return props.tree.notes.value.filter(n=>n.title.toLowerCase().includes(term))
})
const {list,selected,resetSelection,revealSelection,onKey} = usePickerKeys(pages,row=>{
  if (row) void choose(row.id)
})
watch(filter,resetSelection)
// Clipboard denial happens after registering the anchor. Reuse that exact
// entry on retry; a different range needs its own anchor.
watch([first,last,choice,kind],()=>{
  if (!clipboard.value) return
  clipboard.value=''
  anchorId=crypto.randomUUID().replaceAll('-','')
})
const lines = computed(() => page.value?.text.split('\n') ?? [])
const title = computed(()=>props.tree.byId.value.get(page.value?.id || '')?.title || '')
const options = computed(()=>page.value?.choices.filter(c=>c.kind===kind.value) ?? [])
const range = computed(() => {
  const size = lines.value.length
  if (!size) return
  if (kind.value==='page') return {start:0,end:size,label:''}
  if (kind.value!=='range') return options.value[choice.value]
  let start = first.value-1, end = last.value
  if (!Number.isInteger(start) || !Number.isInteger(end) || start<0 || end>size || start>=end) return
  for (const item of page.value!.choices) {
    if (item.kind!=='element' || item.start>=end || item.end<=start) continue
    start = Math.min(start,item.start)
    end = Math.max(end,item.end)
  }
  return {start,end,label:''}
})
const excerpt = computed(()=>{
  const span = range.value
  if (!span) return []
  const start = Math.max(0,span.start-1)
  const end = Math.min(lines.value.length,span.end+1,span.start+40)
  return lines.value.slice(start,end).map((text,i)=>({index:start+i,text}))
})
const heading = computed(()=>intent.value && ({insert:'插入引用',copy:'复制引用',repair:'重新定位',evidence:'绑定原文'}[intent.value.mode]))

async function open(value:Intent) {
  request++
  intent.value = value
  filter.value = error.value = clipboard.value = ''
  page.value = undefined
  resetSelection()
  embed.value = busy.value = loading.value = false
  await nextTick()
  modal.value!.showModal()
  emit('active',true)
  if (value.mode==='evidence' && value.current && props.tree.byId.value.has(value.current.note)) await choose(value.current.note)
  else if (value.mode==='insert' || value.mode==='evidence') input.value?.focus()
  else await choose(value.id)
}
defineExpose({open})
function dismiss() {
  request++
  modal.value?.close()
  intent.value = undefined
  page.value = undefined
  emit('active',false)
}
onDeactivated(dismiss)

async function back() {
  if (busy.value) return
  if (!canChoose.value || !page.value) return dismiss()
  page.value = undefined
  error.value = ''
  await nextTick()
  input.value?.focus()
  revealSelection()
}

async function choose(id:string) {
  const ticket = ++request
  loading.value = true
  error.value = ''
  try {
    const data = await desktopCall<Source>(desktopLibrary.value,'targets',{id})
    if (ticket!==request || !intent.value) return
    if (data.id!==id) throw new Error('无法核实引用来源。')
    const mode = intent.value
    if (mode.mode==='copy' && data.revision!==mode.revision) throw new Error('来源已更新，请重新打开后再选择。')
    page.value = data
    const previous=mode.mode==='copy' ? mode :
      mode.mode==='evidence' && mode.current?.note===id && mode.current.anchor ? mode.current : undefined
    first.value=(previous?.start ?? 0)+1
    last.value=previous?.end ?? 1
    kind.value=previous || mode.mode==='repair' ? 'range' : 'page'
    choice.value = 0
    anchorId = crypto.randomUUID().replaceAll('-','')
  } catch(e) {
    if (ticket===request) error.value=e instanceof Error && e.name==='Error' ? e.message : '无法读取来源，请重试。'
  } finally { if (ticket===request) loading.value=false }
  await nextTick()
  if (ticket===request) {
    if (page.value) modal.value?.querySelector<HTMLElement>('.modes [aria-pressed=true], .selector select')?.focus()
    else input.value?.focus()
  }
}

async function confirm() {
  if (busy.value || loading.value || !intent.value) return
  const source = page.value, span = range.value, operation = intent.value
  if (!source || !span) return
  const ticket = request
  const repair = operation.mode==='repair'
  busy.value = true
  error.value = ''
  try {
    if (operation.mode==='evidence') {
      if (!lines.value.slice(span.start,span.end).some(line=>line.trim())) throw new Error('空白内容不能作为依据。')
      // Do not create orphan anchors if the point form is cancelled.
      operation.accept({note:source.id,title:title.value,revision:source.revision,
        anchor:kind.value==='page' ? null : anchorId,kind:kind.value==='page' ? 'page' : 'range',start:span.start,end:span.end,state:'ok'})
      dismiss()
      return
    }
    let anchor: string | undefined
    if (kind.value!=='page') anchor = repair ? operation.anchor : anchorId
    if (anchor && !clipboard.value) {
      const data = await desktopCall<Anchor>(desktopLibrary.value,'anchors',{
        id:source.id, base:source.revision, kind:kind.value, start:span.start, end:span.end, anchor, repair,
      })
      if (request!==ticket) return
      if (data.id!==source.id || data.anchor!==anchor ||
          data.revision!==source.revision || data.start!==span.start || data.end!==span.end || data.state!=='ok') {
        throw new Error('来源或范围已变化，请重新选择。')
      }
      if (!repair) emit('registered')
    }
    if (repair) {
      dismiss()
      emit('repaired')
      return
    }
    const label = span.label ? title.value+' · '+span.label : title.value
    const markdown = pageLink(source.id,label,anchor,embed.value)
    if (operation.mode==='copy') {
      try { await navigator.clipboard.writeText(markdown) }
      catch { clipboard.value = markdown; return }
      if (ticket!==request) return
      dismiss()
      emit('copied')
    } else {
      dismiss()
      operation.accept(markdown,embed.value)
    }
  } catch(e) {
    if (ticket===request) error.value=e instanceof Error && e.name==='Error' ? e.message : '未能确认定位。请核对后重试。'
  } finally { if (ticket===request) busy.value=false }
}
</script>

<template>
  <dialog ref="modal" :aria-label="heading" @cancel.prevent="back" @click.self="!busy && dismiss()">
    <form v-if="intent" class="card" @submit.prevent="confirm">
      <button type="button" class="icon close" aria-label="关闭引用" :disabled="busy" @click="dismiss"><X/></button>
      <h2>{{ heading }}</h2>
      <template v-if="!page && canChoose">
        <label class="find"><Search/><input ref="input" v-model="filter" placeholder="查找来源页面…" aria-label="查找来源页面"
          autocomplete="off" role="combobox" aria-expanded="true" :aria-controls="listId" :readonly="loading"
          :aria-activedescendant="pages[selected] ? listId+'-'+selected : undefined" @keydown="!loading && onKey($event)"></label>
        <div ref="list" :id="listId" class="options" role="listbox" aria-label="来源页面" :aria-busy="loading">
          <button v-for="(item,i) in pages" :key="item.id" type="button" :disabled="loading"
            :id="listId+'-'+i" role="option" :aria-selected="selected===i" tabindex="-1"
            @pointermove="!loading && (selected=i)" @mousedown.prevent @click="selected=i; choose(item.id)">
            <FileText/><span>{{ item.title }}<small>{{ item.parent ? tree.path(item.parent).map(n=>n.title).join(' / ') : '我的笔记' }}</small></span>
          </button>
        </div>
        <p v-if="!pages.length" role="status">没有匹配的页面</p>
        <div class="tips"><kbd>↑</kbd><kbd>↓</kbd> 选择　<kbd>Enter</kbd> 选择范围　<kbd>Esc</kbd> 取消</div>
      </template>
      <p v-if="loading">正在读取已保存的来源…</p>
      <fieldset v-if="page" :disabled="busy">
        <div class="origin">
          <button v-if="canChoose" type="button" class="icon" aria-label="更换来源" title="更换来源 (Esc)" @click="back"><ArrowLeft/></button>
          <strong>{{ title }}</strong><small>已保存 · 修订 {{ page.revision }}</small>
        </div>
        <div v-if="intent.mode==='insert' || intent.mode==='copy'" class="modes">
          <button type="button" :aria-pressed="!embed" :disabled="!!clipboard" @click="embed=false"><Link2/>跳转链接</button>
          <button type="button" :aria-pressed="embed" :disabled="!!clipboard" @click="embed=true"><PanelsTopLeft/>动态嵌入</button>
        </div>
        <p v-else-if="intent.mode==='repair'">重新定位将更新共用此锚点的所有引用，请核对来源范围。</p>
        <small v-if="intent.mode==='insert' || intent.mode==='copy'" class="hint">{{ embed ? '在笔记内显示内容，随来源保存而更新。' : '即时编辑时，Ctrl + 点击链接可跳转到原文。' }}</small>
        <div class="selector">
          <select aria-label="引用范围" v-model="kind" @change="choice=0">
            <option v-if="intent.mode!=='repair'" value="page">{{ intent.mode==='evidence' ? '页面' : '整页' }}</option>
            <option value="section" :disabled="!page.choices.some(c=>c.kind==='section')">章节</option>
            <option value="element" :disabled="!page.choices.some(c=>c.kind==='element')">{{ intent.mode==='evidence' ? '元素' : '完整元素' }}</option>
            <option value="range">行范围</option>
          </select>
          <template v-if="kind==='range'">
            <input type="number" aria-label="起始行" v-model.number="first" min="1" :max="lines.length" required>
            至
            <input type="number" aria-label="结束行" v-model.number="last" min="1" :max="lines.length" required> 行
          </template>
          <select v-else-if="kind!=='page'" v-model="choice" aria-label="选择目标">
            <option v-for="(item,i) in options" :key="i" :value="i">第 {{ item.start+1 }} 行 · {{ item.label }}</option>
          </select>
        </div>
        <template v-if="range">
          <small class="actual">实际范围：第 {{ range.start+1 }}–{{ range.end }} 行
            <template v-if="range.end-range.start>40"> · 仅展示前 40 行</template>
          </small>
          <div class="excerpt" :key="range.start">
            <div v-for="line in excerpt" :key="line.index" :class="{selected:line.index>=range.start && line.index<range.end}">
              <span>{{ line.index+1 }}</span><code>{{ line.text }}</code>
            </div>
          </div>
        </template>
        <p v-else>请填写有效的起止行。</p>
        <label v-if="clipboard">请手动复制以下入口<input readonly :value="clipboard" @focus="($event.target as HTMLInputElement).select()"></label>
        <div class="row">
          <button type="button" @click="dismiss">取消</button>
          <button class="primary" :disabled="!range" type="submit">{{ intent.mode==='repair' ? '确认重新定位'
            : intent.mode==='evidence' ? '添加依据' : intent.mode==='copy' ? '复制入口' : embed ? '嵌入内容' : '插入链接' }}</button>
        </div>
      </fieldset>
      <p v-if="error" role="alert">{{ error }}</p>
    </form>
  </dialog>
</template>

<style scoped>
dialog { width:min(600px,94vw); background:var(--mc-paper,white) }
.card { max-width:none; max-height:88dvh; background:inherit }
fieldset { border:none; padding:0; margin:0; min-width:0 }
input,select { font:inherit; padding:9px; color:var(--ink); background:var(--mc-paper,white); border:1px solid var(--mc-line,#cad5e6);
  border-radius:7px; outline-color:var(--accent); width:100%; min-width:0 }
.find { display:block; position:relative }
.find svg { width:17px; position:absolute; left:11px; top:50%; transform:translateY(-50%); color:var(--accent) }
.find input { padding-left:38px }
.options { max-height:44dvh; overflow:auto; margin-top:14px; overscroll-behavior:contain }
.options button { width:100%; justify-content:flex-start; gap:12px; text-align:left; padding:9px 12px; height:auto }
.options button svg { color:var(--muted) }
.options button[aria-selected=true], .options button[aria-selected=true]:hover {
  background:var(--mc-selected,var(--pale)); color:var(--accent); box-shadow:inset 3px 0 var(--accent)
}
.options button[aria-selected=true] svg { color:inherit }
.tips { margin-top:12px; border-top:1px solid var(--line); padding-top:14px; font-size:12px; color:var(--muted) }
kbd { padding:1px 5px; border:1px solid var(--line); border-radius:5px; font:12px/1.5 var(--mono); margin-right:3px }
.options span, small, strong { display:block; white-space:nowrap; overflow:hidden; text-overflow:ellipsis }
small { font-size:12px; color:var(--muted); font-weight:400; line-height:1.65 }
.origin,.selector { display:flex; gap:10px; align-items:center; margin-bottom:14px }
.origin small { margin-left:auto; flex:none }
.modes { display:inline-flex; background:var(--mc-side,#f1f3f7) }
.modes [aria-pressed=true] svg { color:var(--mc-citation,#b23a2b) }
.hint { margin:7px 0 14px; white-space:normal }
.selector select:first-child { width:108px; flex:none }
.selector input { max-width:95px }
.actual { margin-bottom:5px }
.excerpt { border:1px solid var(--line); border-radius:7px; max-height:28vh; overflow:auto; padding:6px 0 }
.excerpt div { display:flex; gap:10px; color:var(--muted); line-height:1.65; padding:2px 8px; font-size:13px }
.excerpt span { width:36px; flex:none; text-align:right; user-select:none; color:var(--muted) }
.excerpt code { font-family:var(--mono); white-space:pre-wrap; overflow-wrap:anywhere }
.excerpt .selected { background:var(--mc-side,#ebf2ff); color:var(--ink); box-shadow:inset 2px 0 var(--mc-citation,#b23a2b) }
p[role=alert] { color:#a53939; margin:14px 0 0 }
@media(max-height:640px) {
  .card { padding-block:18px; max-height:94dvh }
  .excerpt { max-height:24dvh }
}
@media(max-width:540px) {
  .tips { display:none }
}
</style>
