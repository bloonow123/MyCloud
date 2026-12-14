<script setup lang="ts">
import { computed, h, nextTick, onDeactivated, onUnmounted, ref, shallowRef, watch } from 'vue'
import { Clock3, FileText, Network, RefreshCw, Search, X } from '@lucide/vue'
import { account, authorized } from './access'
import { desktopCall, desktopLibrary } from './desktop/api'
import type { Destination } from './searchNavigation'
import type { PageTreeState } from './tree'

type Page = { id:string; title:string }
type Hit = Page & { revision:number; line:number; heading:string; snippet:string }
type PointHit = Page & { lit:boolean; snippet:string }
type Visit = Page & { lastAt:string; count:number; seconds:number }

const props = defineProps<{ tree:Pick<PageTreeState,'notes'|'path'> }>()
const emit = defineEmits<{ active:[visible:boolean]; pick:[target:Destination]; point:[id:string] }>()
const modal = ref<HTMLDialogElement>()
const input = ref<HTMLInputElement>()
const list = ref<HTMLElement>()
const query = ref('')
const term = computed(() => query.value.trim())
const points = shallowRef<PointHit[]>([])
const hits = shallowRef<Hit[]>([])
const recent = shallowRef<Visit[]>([])
const selected = ref(0)
const next = ref<number|null>(null)
const visiblePages = ref(40)
const loading = ref(false)
const partial = ref(false)
const error = ref('')
const rebuilding = ref(false)
const notice = ref('')
let timer: number | undefined
let request: AbortController | undefined
let openFirst = false

// Keep title navigation available even when the server cannot return excerpts.
const local = computed(() => {
  if (term.value && (!error.value || hits.value.length)) return []
  const exclude = new Set(recent.value.map(page => page.id))
  const key = term.value.toLowerCase()
  return props.tree.notes.value.filter(p => !exclude.has(p.id) && p.title.toLowerCase().includes(key))
})
const rows = computed<(Page|Hit|Visit|PointHit)[]>(() => [
  ...recent.value, ...points.value, ...hits.value, ...local.value.slice(0,visiblePages.value),
])
const pattern = computed(() => new RegExp('(' + term.value.replace(/[.*+?^${}()|[\]\\]/g,'\\$&') + ')','iu'))
function Highlight({text}:{text:string}) {
  if (!term.value) return text
  return text.split(pattern.value).map((part,i)=>i%2 ? h('mark',part) : part)
}
function breadcrumb(id:string) {
  return props.tree.path(id).slice(0,-1).map(p=>p.title).join(' / ') || '我的笔记'
}
function duration(seconds:number) {
  return seconds < 60 ? Math.round(seconds)+' 秒' : Math.round(seconds/60)+' 分钟'
}

async function load(offset=0) {
  request?.abort()
  const controller = request = new AbortController()
  const q = term.value
  loading.value = true
  error.value = ''
  try {
    const params = new URLSearchParams({q,offset:String(offset),limit:'20'})
    const response = desktopLibrary.value ? null : await authorized(q ? '/api/search?'+params : '/api/recent', {
      signal:AbortSignal.any([controller.signal,AbortSignal.timeout(12000)]),
    })
    if (response && !response.ok) throw new Error()
    const data = response ? await response.json() : await desktopCall(desktopLibrary.value,q?'search':'recent',{q,offset,limit:20})
    if (controller.signal.aborted) return
    if (data.library!==(desktopLibrary.value || account.value?.library) || !Array.isArray(data.results)) throw new Error()
    if (q) {
      if (!offset) points.value = data.points ?? []
      hits.value = offset ? [...hits.value,...data.results] : data.results
      next.value = data.next
      partial.value = data.partial
      if (openFirst && rows.value.length && document.activeElement===input.value) choose(rows.value[0])
    } else recent.value = data.results
  } catch {
    if (controller.signal.aborted) return
    error.value = offset ? '无法加载更多结果。' : q ? '全文搜索暂不可用，以下仅匹配本机页面标题。' : '最近访问暂不可用。'
  } finally {
    if (request === controller) {
      loading.value = false
      openFirst = false
    }
  }
}

function cancelRead() {
  openFirst = false
  window.clearTimeout(timer)
  request?.abort()
  request = undefined
}

function refresh() {
  cancelRead()
  points.value = []
  hits.value = []
  recent.value = []
  visiblePages.value = 40
  selected.value = 0
  next.value = null
  partial.value = false
  error.value = ''
  list.value?.scrollTo(0,0)
  if (!modal.value?.open) return
  loading.value = true
  if (term.value) timer = window.setTimeout(()=>load(),130)
  else void load()
}
watch(term,refresh)

async function rebuild() {
  const active = desktopLibrary.value || account.value?.library
  if (!active || rebuilding.value) return
  rebuilding.value = true
  notice.value = ''
  try {
    const response = desktopLibrary.value ? null : await authorized('/api/search/rebuild',{
      method:'POST', headers:{'Content-Type':'application/json'},
      body:JSON.stringify({library:active}), signal:AbortSignal.timeout(60000),
    })
    if (response && !response.ok) throw new Error()
    const data = response ? await response.json() : await desktopCall(active,'rebuild')
    if (data.library!==active) throw new Error()
    notice.value = data.partial ? '索引未完整重建。' : '已重建索引 · '+data.count+' 页'
    refresh()
  } catch {
    notice.value = '未能确认重建结果，请稍后再试。'
  } finally { rebuilding.value = false }
}

function open() {
  if (!account.value && !desktopLibrary.value) return
  notice.value = ''
  modal.value!.showModal()
  emit('active',true)
  input.value!.select()
  refresh()
}
defineExpose({open})
function dismiss() {
  cancelRead()
  modal.value?.close()
  emit('active',false)
}
onDeactivated(()=>{
  dismiss()
  query.value = ''
  recent.value = []
  points.value = []
  hits.value = []
})
onUnmounted(cancelRead)

function choose(row:Page|Hit|Visit|PointHit) {
  dismiss()
  if ('lit' in row) return emit('point',row.id)
  emit('pick', 'line' in row
    ? {id:row.id,line:row.line,revision:row.revision,query:term.value}
    : {id:row.id})
}
async function onKey(event:KeyboardEvent) {
  if (event.isComposing) return
  if (event.key==='Enter') {
    event.preventDefault()
    const row = rows.value[selected.value]
    if (row) choose(row)
    else if (loading.value && term.value) {
      const key = term.value.toLowerCase()
      const title = props.tree.notes.value.find(p=>p.title.toLowerCase().includes(key))
      if (title) choose(title)
      else {
        // Enter before the debounce expires applies to this query only.
        openFirst = true
        if (!request) {
          window.clearTimeout(timer)
          void load()
        }
      }
    }
    return
  }
  if (!['ArrowDown','ArrowUp'].includes(event.key) || !rows.value.length) return
  event.preventDefault()
  const count = rows.value.length
  selected.value = (selected.value + (event.key==='ArrowDown' ? 1 : -1) + count) % count
  await nextTick()
  list.value?.querySelector('[aria-selected=true]')?.scrollIntoView({block:'nearest'})
}
</script>

<template>
  <dialog ref="modal" aria-label="全局搜索" @click.self="dismiss" @cancel.prevent="dismiss">
    <div class="palette">
      <div class="search-bar">
        <Search/>
        <input ref="input" v-model="query" maxlength="128" autofocus autocomplete="off" spellcheck="false"
          aria-label="搜索页面标题、章节或正文" placeholder="搜索页面标题、章节或正文…" role="combobox"
          aria-expanded="true" aria-controls="matches" :aria-activedescendant="rows[selected] ? 'hit-'+selected : undefined"
          @keydown="onKey">
        <button v-if="query" class="icon" aria-label="清空搜索" @click="query=''; input?.focus()"><X/></button>
        <button class="escape" aria-label="关闭搜索" @click="dismiss">Esc</button>
      </div>
      <div ref="list" class="matches">
        <div v-if="error" role="alert" class="problem">{{ error }}<button @click="load(next ?? 0)">重试</button></div>
        <p v-if="partial" class="problem">索引不完整，部分页面可能未列出。</p>
        <div id="matches" role="listbox" :aria-busy="loading" aria-label="搜索结果">
          <template v-for="(row,i) in rows" :key="i">
            <div v-if="i===0 && points.length" class="category">知识点</div>
            <div v-else-if="i===points.length || (i===recent.length && !term)" class="category">
              {{ term ? hits.length ? '已保存的页面' : '标题匹配' : i < recent.length ? '最近访问' : recent.length ? '其他页面' : '全部页面' }}
            </div>
            <button :id="'hit-'+i" class="result" :class="{'search-hit':'line' in row,'recent-hit':'lastAt' in row}"
              :data-id="row.id" :data-line="'line' in row ? row.line : undefined" role="option"
              :aria-selected="i===selected" tabindex="-1" @mousemove="selected=i" @mousedown.prevent @click="choose(row)">
              <Clock3 v-if="'lastAt' in row"/><Network v-else-if="'lit' in row"/><FileText v-else/>
              <span class="content">
                <span class="topic"><Highlight :text="row.title"/>
                  <template v-if="'heading' in row && row.heading && row.heading!==row.title">
                    <span class="divider"> / </span><Highlight :text="row.heading"/>
                  </template>
                </span>
                <span v-if="'snippet' in row && row.snippet" class="snippet"><Highlight :text="row.snippet"/></span>
                <small v-if="'lit' in row">知识云图 / {{ row.lit ? '亮点' : '灰点' }}</small>
                <small v-else>{{ breadcrumb(row.id) }}</small>
              </span>
              <span v-if="'lastAt' in row" class="usage">
                <time :title="row.lastAt+' UTC+08:00'">{{ row.lastAt.slice(0,16) }}</time>
                <small>{{ row.count }} 次 · 约 {{ duration(row.seconds) }}</small>
              </span>
              <small v-else-if="'line' in row && row.line" class="position">第 {{ row.line }} 行</small>
            </button>
          </template>
        </div>
        <p v-if="loading" role="status">{{ term ? '正在搜索…' : '正在读取最近访问…' }}</p>
        <template v-else>
          <p v-if="!rows.length && !error" role="status">{{ term ? '没有找到匹配的页面' : '暂无页面' }}</p>
          <button v-if="next!==null && !error" class="more" @click="load(next)">加载更多</button>
          <button v-else-if="local.length>visiblePages" class="more" @click="visiblePages+=40">加载更多</button>
        </template>
      </div>
      <div class="search-foot">
        <span class="tips"><kbd>↑</kbd><kbd>↓</kbd> 选择　<kbd>Enter</kbd> 打开</span>
        <span role="status">{{ notice }}</span>
        <button :disabled="rebuilding" @click="rebuild"><RefreshCw/>{{ rebuilding ? '重建中…' : '重建索引' }}</button>
      </div>
    </div>
  </dialog>
</template>

<style scoped>
dialog { width:min(660px,94vw); background:white; box-shadow:0 20px 75px #14264932; margin: min(14dvh,120px) auto auto }
.palette { display:flex; flex-direction:column; max-height:75dvh }
.search-bar, .search-foot { display:flex; align-items:center; gap:10px; border-bottom:1px solid var(--line); padding:0 18px; flex:none }
.search-bar { height:62px }
.search-bar > svg { width:21px; height:21px; color:var(--accent) }
input { flex:1; min-width:0; height:100%; font-size:16px; color:inherit; border:none; outline:none; background:none }
input::placeholder { color:#8995a9 }
.escape, kbd { height:auto; padding:2px 6px; border:1px solid var(--line); border-radius:5px; color:var(--muted); font:12px/1.5 var(--mono) }
.matches { padding:8px 10px; overflow:auto; overscroll-behavior:contain; min-height:98px }
.category { font-size:12px; color:var(--muted); font-weight:550; padding:10px 12px 6px }
.result { width:100%; height:auto; padding:10px 12px; gap:12px; justify-content:flex-start; text-align:left; border-radius:8px }
.result[aria-selected=true], .result[aria-selected=true]:hover { background:var(--pale) }
.result svg { color:#8090aa }
.result[aria-selected=true] svg, .result[aria-selected=true] .topic { color:#2156bc }
.content { min-width:0; flex:1 }
.topic, .snippet, small { display:block; overflow:hidden; text-overflow:ellipsis; line-height:1.5 }
.topic { font-weight:550 }
.divider { color:#97a5bd }
.snippet { margin-top:2px; color:#425473; font-size:13px; white-space:normal; overflow-wrap:anywhere;
  display:-webkit-box; -webkit-line-clamp:2; -webkit-box-orient:vertical }
small { color:var(--muted); font-size:12px; margin-top:2px }
.usage, .position { color:#5e708e; font-size:12px; text-align:right; font-variant-numeric:tabular-nums }
.result :deep(mark) { color:inherit; background:#ffdf92; border-radius:2px }
.search-foot { min-height:46px; border-top:1px solid var(--line); border-bottom:0; font-size:12px; color:var(--muted) }
.search-foot button { font-size:12px; margin-left:auto; padding:0 6px }
.search-foot button svg { width:14px }
kbd { padding:1px 5px; margin-right:3px }
p { text-align:center; color:var(--muted); padding:24px 8px; font-size:13px }
.problem { color:#905916; background:#fff5df; border-radius:6px; padding:6px 12px; font-size:13px }
.problem button, .more { color:var(--accent) }
.more { width:100%; margin-top:5px }
@media(max-width:540px) {
  .search-bar, .search-foot { padding-inline:12px; gap:6px }
  .result { padding:8px; gap:8px }
  .tips, .usage time, .result svg { display:none }
}
</style>
