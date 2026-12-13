<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import {
  ArrowLeft, Check, CircleAlert, FileText, FlaskConical, Link2, RotateCcw, Save,
} from '@lucide/vue'

defineEmits<{close: []}>()

const modes = { explicit: 'A 显式标记', implicit: 'B 隐式定位' }
const kinds = { range: '行范围', section: '章节', element: '表格' }
type Edit = {from: number; to: number; insert: string}
type Source = {
  id: string; mode: keyof typeof modes; kind: keyof typeof kinds; revision: number
  text: string; state: 'ok'|'unresolved'|'missing'; start: number|null; end: number|null
  excerpt: string
  readers: {title: string; before: string; after: string}[]
  actions: {id: string; label: string}[]
}
type Change = {
  library: string; id: string; base: number; requestId: string
  action?: string; text?: string; edits?: Edit[]; confirm?: string
}
type Trial = {
  saved: Source; draft: string; edits: Edit[]|null; error?: string; stale?: boolean; pending?: Change; applied?: string
}
type Question = {title: string; reason: string; affected?: string[]; accept: () => void}

const trials = ref<Trial[]>([])
const mode = ref<Source['mode']>('implicit')
const kind = ref<Source['kind']>('range')
const active = computed(() => trials.value.find(t => t.saved.mode === mode.value && t.saved.kind === kind.value))
const source = computed(() => active.value?.saved)
const dirty = computed(() => active.value?.draft !== source.value?.text)
const busy = ref(false)
const error = ref('')
const lab = ref<HTMLElement>()
const field = ref<HTMLTextAreaElement>()
const lines = ref<HTMLElement>()
const modal = ref<HTMLDialogElement>()
const question = shallowRef<Question>()
let library = ''

function fresh(saved: Source): Trial {
  return {saved, draft:saved.text, edits:[]}
}

async function load(previous?: Trial) {
  busy.value = true
  error.value = ''
  try {
    const response = await fetch('/api/references', {cache:'no-store', signal:AbortSignal.timeout(10000)})
    if (!response.ok) throw new Error()
    const data: {library:string; sources:Source[]} = await response.json()
    if (previous) {
      const latest = data.sources.find(s=>s.id===previous.saved.id)
      if (!latest || data.library !== library) throw new Error()
      trials.value[trials.value.indexOf(previous)] = fresh(latest)
    } else {
      trials.value = data.sources.map(fresh)
      library = data.library
    }
  } catch {
    if (previous) previous.error = '无法载入同一实验库。请保留输入，确认本机服务是否已重启。'
    else error.value = '暂时无法读取实验样例，请检查本机服务。'
  } finally { busy.value = false }
}

// Identical paragraphs can produce the same snapshot after different edits.
// Only keep a trace when the browser supplied a verifiable edit location.
let selection: {start:number; end:number}|undefined
let composing = false
function beginComposition(event:CompositionEvent) {
  const area = event.target as HTMLTextAreaElement
  selection = {start:area.selectionStart, end:area.selectionEnd}
  composing = true
}
function endComposition(event:CompositionEvent) {
  composing = false
  onInput(event)
}
function beforeInput(event: InputEvent) {
  if (composing) return
  const area = event.target as HTMLTextAreaElement
  selection = undefined
  if (!event.isComposing && /^(insertText|insertFromPaste|insertLineBreak|deleteContentBackward|deleteContentForward|deleteByCut)$/.test(event.inputType)) {
    selection = {start:area.selectionStart, end:area.selectionEnd}
  }
}
function onInput(event: Event) {
  // Commit the IME selection as one splice, not a series of provisional syllables.
  if (composing) return
  const t = active.value!
  const original = t.draft
  const text = (event.target as HTMLTextAreaElement).value
  const range = selection
  selection = undefined
  t.draft = text
  if (text === original) return
  if (!t.edits || !range || t.edits.length >= 512) {
    t.edits = null
    return
  }
  let {start, end} = range
  const type = (event as InputEvent).inputType
  if (start === end && original.length > text.length) {
    if (type === 'deleteContentBackward') start -= original.length - text.length
    if (type === 'deleteContentForward') end += original.length - text.length
  }
  const prefix = original.slice(0, start), tail = original.slice(end)
  if (start < 0 || end > original.length || text.length < prefix.length + tail.length ||
      !text.startsWith(prefix) || !text.endsWith(tail)) {
    t.edits = null
    return
  }
  const from = Array.from(prefix).length
  t.edits.push({from, to:from + Array.from(original.slice(start, end)).length, insert:text.slice(start, text.length - tail.length)})
}

function ask(q: Question) {
  question.value = q
  modal.value?.showModal()
}
function confirm() {
  modal.value?.close()
  question.value?.accept()
}

async function submit(t: Trial, command: Change) {
  if (busy.value) return
  busy.value = true
  t.error = ''
  try {
    const response = await fetch('/api/references', {
      method:'POST', headers:{'Content-Type':'application/json','X-MyCloud':'editor'},
      body:JSON.stringify(command), signal:AbortSignal.timeout(15000),
    })
    const result = await response.json()
    if (response.status === 412 && result.token) {
      t.pending = undefined
      ask({
        title:'以下引用将受影响', reason:result.error, affected:result.affected,
        accept:()=>submit(t, {...command, confirm:result.token}),
      })
    } else if (!response.ok && response.status < 500) {
      t.pending = undefined
      t.stale = response.status === 409
      t.error = result.error || '未能保存，请检查来源内容。'
    } else {
      if (!response.ok || result.id !== t.saved.id || typeof result.text !== 'string') throw new Error()
      trials.value[trials.value.indexOf(t)] = {...fresh(result), applied:command.action}
    }
  } catch {
    t.pending = command
    t.error = '保存结果尚未核实，输入已保留。重试只会提交同一份请求。'
  } finally { busy.value = false }
}
function save(action?: string) {
  const t = active.value
  if (!t || busy.value || t.stale || t.pending || (!action && !dirty.value)) return
  const change: Change = {library, id:t.saved.id, base:t.saved.revision, requestId:crypto.randomUUID()}
  if (action) change.action = action
  else {
    change.text = t.draft
    if (t.edits) {
      change.edits = t.edits
      // If evidence is lost the implicit binding will require confirmation.
      if (new Blob([JSON.stringify(change)]).size > 128 * 1024) delete change.edits
    }
  }
  if (dirty.value && action) {
    ask({ title:'放弃未保存的修改？', reason:'演示从初始样例开始，将替换当前组的内容。', accept:()=>submit(t,change) })
  } else void submit(t, change)
}
function reload(t: Trial) {
  ask({ title:'重新载入来源？', reason:'将替换本组当前输入。请先复制需要保留的内容。', accept:()=>load(t) })
}

function targetLine(n:number) {
  const s=source.value
  return !dirty.value && s?.state==='ok' && s.start!==null && s.end!==null && n>=s.start && n<=s.end
}
function locate() {
  const s=source.value
  const el=field.value
  if (!el || !s?.start || !s.end || dirty.value) return
  const rows=s.text.split('\n')
  const from=rows.slice(0,s.start-1).reduce((pos,row)=>pos+row.length+1,0)
  el.focus()
  el.setSelectionRange(from, from+rows.slice(s.start-1,s.end).join('\n').length)
  el.scrollTop=Math.max(0,(lines.value?.querySelector<HTMLElement>('.target')?.offsetTop ?? 0)-40)
}
function syncScroll() {
  if (lines.value && field.value) lines.value.scrollTop = field.value.scrollTop
}
watch(active, () => {
  composing=false
  selection=undefined
  if (field.value) field.value.scrollTop=0
  syncScroll()
}, {flush:'post'})
function onKey(event: KeyboardEvent) {
  if (!lab.value?.getClientRects().length || !(event.metaKey || event.ctrlKey) || event.key.toLowerCase()!=='s') return
  event.preventDefault()
  if (!event.isComposing && !modal.value?.open) save()
}
function beforeUnload(event: BeforeUnloadEvent) {
  if (busy.value || trials.value.some(t=>t.pending || t.draft!==t.saved.text)) {
    event.preventDefault()
    event.returnValue=true
  }
}
onMounted(()=>{
  window.addEventListener('keydown',onKey)
  window.addEventListener('beforeunload',beforeUnload)
  void load()
})
onUnmounted(()=>{
  window.removeEventListener('keydown',onKey)
  window.removeEventListener('beforeunload',beforeUnload)
})
</script>

<template>
  <div ref="lab" class="ref-lab">
    <div class="lab-title">
      <button class="back" @click="$emit('close')"><ArrowLeft/>返回编辑器</button>
      <h1><FlaskConical/>引用实验</h1>
      <span>独立样例 · 重启服务后重置</span>
    </div>
    <div v-if="source && active" class="bench">
      <div class="controls">
        <div class="switch" role="group" aria-label="定位方式">
          <button v-for="(name,key) in modes" :key="key" :aria-pressed="mode===key" :disabled="busy" @click="mode=key">{{ name }}</button>
        </div>
        <span>{{ mode==='implicit'?'定位信息保存在正文之外':'定位标记写在 Markdown 中' }}</span>
        <div class="switch" role="group" aria-label="引用目标">
          <button v-for="(name,key) in kinds" :key="key" :aria-pressed="kind===key" :disabled="busy" @click="kind=key">{{ name }}</button>
        </div>
      </div>
      <section class="source panel">
        <div class="panel-head">
          <FileText/><h2>中点算例</h2><span>Markdown</span>
          <button v-for="item in source.actions.filter(a=>a.id==='reset')" :key="item.id" class="reset"
            :disabled="busy || !!active.pending || active.stale" @click="save(item.id)"><RotateCcw/>{{ item.label }}</button>
        </div>
        <div class="presets">
          <span>点选操作，从初始样例演示并保存当前组</span>
          <div>
            <button v-for="item in source.actions.filter(a=>a.id!=='reset')" :key="item.id"
              :class="{applied:active.applied===item.id && !dirty}"
              :disabled="busy || !!active.pending || active.stale" @click="save(item.id)">{{ item.label }}</button>
          </div>
        </div>
        <div class="sheet">
          <div ref="lines" class="lines" aria-hidden="true">
            <div v-for="(row,i) in active.draft.split('\n')" :key="i" :class="{target:targetLine(i+1)}"><span>{{ i+1 }}</span>{{ row || '\u200b' }}</div>
          </div>
          <textarea ref="field" :key="source.id" aria-label="来源 Markdown" :value="active.draft"
            spellcheck="false" :readonly="busy || !!active.pending"
            @scroll="syncScroll" @beforeinput="beforeInput" @input="onInput"
            @compositionstart="beginComposition" @compositionend="endComposition"></textarea>
        </div>
        <div v-if="active.error" role="alert" class="warning">
          <span>{{ active.error }}</span>
          <button v-if="active.stale" :disabled="busy" @click="reload(active)">重新载入</button>
          <button v-if="active.pending" :disabled="busy" @click="submit(active,active.pending)">重试原请求</button>
        </div>
        <div v-else-if="source.state!=='ok'" class="warning">
          {{ source.state==='missing' ? '标记或正文已移除。' : '目标不唯一或编辑依据不足。' }}不自动重新绑定，请还原样例后再试。
        </div>
        <div class="save-row">
          <span aria-live="polite">{{ busy ? '处理中…' : active.pending ? '结果待核' : dirty ? '尚未保存' : '已保存' }} · 版本 {{ source.revision }}</span>
          <button class="primary" title="Ctrl+S" :disabled="!dirty || busy || active.stale || !!active.pending" @click="save()">
            <Save/>保存来源
          </button>
        </div>
      </section>
      <section class="panel readers">
        <div class="panel-head">
          <Link2/><h2>引用方</h2><span>{{ source.readers.length }} 处</span>
          <span class="right">{{ dirty?'显示上次保存的内容':'只读预览' }}</span>
        </div>
        <div class="reader-list">
          <article v-for="(reader,i) in source.readers" :key="i">
            <h3>{{ reader.title }}</h3>
            <p v-if="reader.before">{{ reader.before }}</p>
            <blockquote :class="{invalid:source.state!=='ok'}">
              <button v-if="source.state==='ok'" class="bound" :disabled="dirty" @click="locate">
                <Check/>中点算例 · 第 {{ source.start }}{{ source.end===source.start?'':'–'+source.end }} 行
                <span>{{ source.excerpt.includes('〔循环引用：') ? '查看循环来源' : '定位原文' }}</span>
              </button>
              <div v-else class="bound"><CircleAlert/>{{ source.state==='missing'?'来源已失效':'待重新定位' }}</div>
              <p v-if="source.state==='ok'" :class="{mono:kind==='element'}">{{ source.excerpt }}</p>
              <p v-else>保留引用入口，不展示未经确认的内容。</p>
            </blockquote>
            <p v-if="reader.after">{{ reader.after }}</p>
          </article>
        </div>
      </section>
    </div>
    <div v-else class="empty-lab">{{ error || '正在读取实验样例…' }}<button v-if="error" @click="load()">重试</button></div>
    <dialog ref="modal" aria-labelledby="question" @cancel="question=undefined">
      <div v-if="question" class="question">
        <h2 id="question">{{ question.title }}</h2>
        <p>{{ question.reason }}</p>
        <ul v-if="question.affected?.length"><li v-for="(name,i) in question.affected" :key="i">{{ name }}</li></ul>
        <div><button autofocus @click="modal?.close()">取消</button><button class="primary" @click="confirm">确认继续</button></div>
      </div>
    </dialog>
  </div>
</template>

<style scoped>
.ref-lab { --quiet:#67758d; height:100dvh; overflow:auto; background:var(--sidebar) }
.lab-title,.panel-head,.switch,.controls,.save-row,.warning,.bound,h1 {
  display:flex; align-items:center; gap:9px
}
.lab-title { height:63px; background:white; border-bottom:1px solid var(--line); padding:0 25px }
.back { color:#4e5e77; margin-left:-10px }
h1 { font-size:17px; margin:0 0 0 4px; padding-left:22px; border-left:1px solid var(--line) }
h1 svg,.panel-head>svg { color:var(--accent); width:19px; height:19px }
.lab-title>span,.right,.reset,.controls .switch:last-child { margin-left:auto }
.bench { display:grid; grid-template-columns:minmax(0,1.12fr) minmax(0,1fr); grid-template-rows:auto minmax(0,1fr);
  width:min(1440px,100%); margin:auto; padding:25px 32px 30px; gap:21px; height:calc(100dvh - 63px); min-height:580px }
.controls { grid-column:1/-1; gap:16px }
.lab-title>span,.controls>span,.panel-head>span,.save-row>span,.presets>span { font-size:13px; color:var(--quiet) }
.switch { gap:2px; border-radius:8px; background:#e9edf4; padding:3px }
.switch button { color:#53617b; padding:0 15px; height:31px }
.switch button[aria-pressed=true] { background:#fff; color:var(--accent); box-shadow:0 1px 3px #192e5d24; font-weight:600 }
.panel { border:1px solid #dfe5ed; background:white; border-radius:12px; overflow:hidden; display:flex; flex-direction:column;
  box-shadow:0 2px 4px #16294904 }
.panel-head { padding:0 22px; min-height:58px; border-bottom:1px solid var(--line) }
h2,h3 { font-size:16px; font-weight:600; margin:0 }
.reset { color:var(--quiet); font-size:13px; margin-right:-8px }
.reset svg,.bound svg { width:15px }
.presets { border-bottom:1px solid var(--line); background:#fcfdff; padding:15px 22px 16px }
.presets>div { margin-top:10px; display:flex; flex-wrap:wrap; gap:7px }
.presets button { padding:0 9px; border:1px solid #dfe5ed; background:white; font-size:13px; height:29px; color:#40516c }
.presets button:not(:disabled):hover,.presets button.applied { color:var(--accent); border-color:#bdcdf4; background:#f0f5ff }
.sheet { position:relative; flex:1; min-height:80px }
.sheet:focus-within { box-shadow:inset 0 0 0 1px #aec6ff }
.lines,textarea { position:absolute; inset:0; border:0; padding:18px 0; width:100%; height:100%; margin:0;
  overflow-y:scroll; white-space:pre-wrap; word-break:break-all; font:15px/27px var(--mono); tab-size:4 }
textarea { background:transparent; color:var(--ink); caret-color:var(--accent); padding-inline:54px 18px; outline:none; resize:none }
.lines { pointer-events:none; color:transparent; scrollbar-color:transparent transparent }
.lines>div { position:relative; padding-inline:54px 18px }
.lines span { position:absolute; left:0; width:39px; text-align:right; font-size:12px; color:#99a4b5 }
.lines .target { background:#edf4ff; box-shadow:inset 3px 0 0 #74a0f2 }
.target span { color:var(--accent) }
.save-row { padding:13px 21px; justify-content:space-between; border-top:1px solid var(--line) }
.warning { background:#fff5e5; color:#905415; padding:10px 18px; font-size:13px; line-height:1.7 }
.warning button { margin-left:auto; background:#ffebc8 }
.reader-list { flex:1; overflow:auto; padding:0 24px }
article { padding:22px 0 23px }
article+article { border-top:1px solid var(--line) }
h3 { font-size:18px; margin-bottom:12px }
p { white-space:pre-wrap; overflow-wrap:anywhere; line-height:1.8; color:#4a5669 }
blockquote { border-left:3px solid #6695ed; margin:13px 0; padding:12px 16px; background:#f2f6ff; border-radius:0 6px 6px 0 }
.bound { color:#305eb6; font-size:12px; gap:5px; margin-bottom:6px }
button.bound { height:22px; width:100%; justify-content:flex-start; padding:0 }
.bound span { margin-left:auto }
blockquote p { color:var(--ink); font-size:15px }
blockquote.invalid { background:#fff8ed; border-color:#dfa04e }
.invalid .bound { color:#965d19 }
.mono { font:14px/1.65 var(--mono) }
.empty-lab { text-align:center; margin:24vh auto; color:var(--muted) }
.question { background:white; padding:26px 28px; overflow-wrap:anywhere }
.question p,.question ul { margin:14px 0; line-height:1.8 }
.question>div { display:flex; justify-content:flex-end; gap:8px }
@media(max-width:960px) {
  .bench { padding:16px; gap:14px }
  .switch button { padding:0 9px }
  .controls>span { display:none }
}
@media(max-width:760px) {
  .bench { grid-template-columns:1fr; grid-template-rows:auto minmax(520px,65vh) auto; height:auto }
  .controls { flex-wrap:wrap; gap:10px }
  .lab-title>span { display:none }
  .reader-list { padding-inline:17px }
}
</style>
