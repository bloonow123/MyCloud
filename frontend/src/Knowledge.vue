<script setup lang="ts">
import { computed, nextTick, onActivated, ref, shallowRef, watch } from 'vue'
import { ArrowLeft, ArrowUpRight, Clock3, FileText, GitMerge, Link2, Network, Pencil, Plus, RefreshCw, Search, X } from '@lucide/vue'
import { desktopCall, desktopLibrary } from './desktop/api'
import PointDialog from './PointDialog.vue'
import PointMap from './PointMap.vue'
import type { Area } from './mapLayout'
import ReferenceDialog from './ReferenceDialog.vue'
import { bindingLabel, sameSource, type Binding, type PointState } from './points'
import type { Citation, Layer } from './citations'
import type { Destination } from './searchNavigation'
import TraceDialog from './TraceDialog.vue'
import { useMapSearch } from './mapSearch'
import type { PageTreeState } from './tree'
import { useVisits } from './visits'

type MapTree=Pick<PageTreeState,'notes'|'byId'|'path'|'refresh'>
const props = defineProps<{model:PointState; tree:MapTree; visible:boolean; selected?:string}>()
const emit = defineEmits<{active:[active:boolean];back:[]; select:[id?:string]; read:[binding:Binding]; document:[hit:Destination]; repaired:[]}>()
const {points,byId,version,busy,pending,retry,warning} = props.model
const current = computed(()=>byId.value.get(props.selected ?? ''))
const selectedArea = shallowRef<Area>()
const hasPinnedIslands = computed(()=>props.tree.notes.value.some(n=>n.island))
const showList = ref(false)
const {query,limit,hits,status,matches,local,shown} = useMapSearch(props.model,()=>props.visible)
const map = ref<InstanceType<typeof PointMap>>()
const trace = ref<InstanceType<typeof TraceDialog>>()
const tracing = ref(false)
const layer = ref<Layer>('point')
const preview = shallowRef<Binding>()
const excerpt = ref('')
const excerptIssue = ref('')
const home = computed(()=>{
  const point=current.value
  if (!point) return ''
  const page=point.home ?? point.bindings.find(b=>b.state==='ok')?.note
  const path=page ? props.tree.path(page) : []
  return path.length ? path.slice(0,2).map(n=>n.title).join(' / ') :
    point.home ? '未分类 · 归属页已移除' : '未分类'
})
const snippet = computed(()=>{
  if (layer.value!=='excerpt' || !current.value) return
  // An explicitly chosen source must never fall back to a different one.
  return current.value.bindings.find(b=>b.state==='ok' && (!preview.value || sameSource(b,preview.value)))
})
watch(()=>props.selected,(id)=>{
  preview.value=undefined
  showList.value=false
  if (id) selectedArea.value=undefined
})
watch(()=>props.tree.notes.value,(list)=>{
  const area=selectedArea.value
  if (!area) return
  const page=list.find(p=>p.id===area.id)
  if (!page) { selectedArea.value=undefined; return }
  if (page.title!==area.name) selectedArea.value={...area,name:page.title}
})
watch([current,snippet,desktopLibrary,()=>props.visible],async ([point,binding,library,visible],_,cleanup)=>{
  excerpt.value=excerptIssue.value=''
  if (!point || !binding || !library || !visible) return
  const controller=new AbortController()
  cleanup(()=>controller.abort())
  const {note,anchor,revision,start,end}=binding
  try {
    const result=await desktopCall<Pick<Binding,'note'|'anchor'|'revision'|'start'|'end'> &
      {id:string;text:string;truncated:boolean}>(library,'points.excerpt',{id:point.id,note,anchor,revision})
    if (controller.signal.aborted) return
    if (result.id!==point.id || result.note!==note ||
        result.anchor!==anchor || result.start!==start || result.end!==end || result.revision!==revision ||
        typeof result.text!=='string') throw new Error()
    excerpt.value=result.text+(result.truncated?'…':'')
  } catch {
    if (!controller.signal.aborted) excerptIssue.value='无法核实当前摘录，请刷新云图。'
  }
})
function peek(item:Binding) {
  preview.value=item
  map.value?.showExcerpt()
}
const input = ref<HTMLInputElement>()
const edit = ref<InstanceType<typeof PointDialog>>()
const picker = ref<InstanceType<typeof ReferenceDialog>>()
const editing = ref(false)
const picking = ref(false)
const loading = ref(false)
const error = ref('')
const message = ref('')
const rejected = ref('')
const locked = computed(()=>busy.value || !!pending.value || !version.value || loading.value)
const incoming = computed(()=>points.value.flatMap(point=>point.id===props.selected ? [] :
  point.references.filter(r=>r.target===props.selected).map(r=>({id:point.id,name:point.name,context:r.context}))))

const modalActive=computed(()=>editing.value || picking.value || tracing.value)
watch(modalActive,active=>emit('active',active))
useVisits(()=>props.visible && desktopLibrary.value && !modalActive.value && !loading.value ? current.value?.id : undefined,'point')

let request = 0
async function reload() {
  const ticket = ++request
  error.value = message.value = ''
  loading.value = true
  try {
    await Promise.all([props.model.refresh(),props.tree.refresh()])
    if (ticket!==request || !props.visible) return
    if (props.selected && !current.value && !pending.value) {
      message.value='此知识点已合并或不存在，可按原名称查找。'
      emit('select')
    }
  } catch {
    if (ticket===request) error.value='无法更新云图，请核对知识库。'
  } finally {
    if (ticket===request) loading.value=false
  }
}
watch(()=>props.visible,visible=>{ if (visible) void reload() },{immediate:true})
onActivated(()=>{ if (props.visible && !editing.value && !loading.value) void reload() })
async function focus() {
  if (modalActive.value) return
  showList.value=true
  await nextTick()
  input.value?.focus()
  input.value?.select()
}
function firstMatch(event:KeyboardEvent) {
  if (event.isComposing) return
  if (shown.value.length) choose(shown.value[0].id)
  else if (hits.value.length) emit('document',{...hits.value[0],query:query.value.trim()})
}
defineExpose({focus})
function choose(id?:string) {
  showList.value=false
  message.value=''
  if (id) selectedArea.value=undefined
  if (id && id===props.selected) map.value?.reveal(id)
  emit('select',id)
}
function chooseArea(area:Area|undefined) {
  showList.value=false
  message.value=''
  if (area && area.id!=='@unassigned' && props.tree.byId.value.has(area.id)) {
    emit('select')
    selectedArea.value=area
  } else {
    selectedArea.value=undefined
  }
}
function openAreaPage(area:Area) {
  const page=props.tree.byId.value.get(area.id)
  if (page) emit('document',{id:page.id,revision:page.revision})
}
function saved(id:string) {
  query.value=''
  choose(id)
  message.value='知识点已保存'
}
async function reconcile() {
  const command = pending.value?.command
  error.value=''
  try {
    const result = await props.model.submit()
    if (result) saved(result.id)
  } catch(e) {
    error.value=e instanceof Error ? e.message : '无法核实知识点变更。'
    // A previously undelivered edit can be rejected on retry. Preserve its
    // contents for review, without giving it a fresh baseline or resending.
    if (command?.action==='put' && pending.value?.command!==command) {
      const {name,question,lit,aliases,bindings,references,home} = command
      rejected.value = [name,question,lit?'亮点':'灰点',...aliases,
        home && '归属：'+(props.tree.byId.value.get(home)?.title || home),
        ...bindings.map(b=>'原文：'+(props.tree.byId.value.get(b.note)?.title || b.note)+' · 修订 '+b.revision+
          (b.start!==undefined ? ' · 第 '+(b.start+1)+'–'+b.end+' 行' : b.anchor ? ' · '+b.anchor : '')),
        ...references.map(r=>(byId.value.get(r.target)?.name || r.target)+'：'+r.context+
          (r.evidence ? ' · 出处：'+r.evidence.note+' / '+(r.evidence.anchor || '整页') : ''))].filter(Boolean).join('\n')
    }
  }
}

async function read(binding:Binding, citation?:Citation) {
  const source=citation?.source ?? props.selected
  const selection=props.selected
  if (!source) return
  // Revalidate this exact source and optional citation, not the entire graph.
  const ticket=++request
  error.value=''
  loading.value=true
  const {note,anchor,revision,kind,start,end}=binding
  try {
    const checked=await desktopCall<Binding>(desktopLibrary.value,'points.read',{
      id:source,note,anchor,revision,kind,start,end,
      citation:citation && {target:citation.link.target,context:citation.link.context},
    })
    if (request!==ticket || !props.visible || props.selected!==selection || modalActive.value) return
    if (!sameSource(checked,binding) || checked.state!=='ok' || checked.revision!==revision ||
        checked.kind!==kind || checked.start!==start || checked.end!==end) throw new Error('依据已变化，请刷新云图。')
    emit('read',checked)
  } catch(e) {
    if (request===ticket) error.value=e instanceof Error ? e.message : '无法核实来源。'
  } finally {
    if (request===ticket) loading.value=false
  }
}
function follow(citation:Citation) {
  const item=byId.value.get(citation.source)?.bindings.find(b=>sameSource(b,citation.link.evidence))
  if (item) void read(item,citation)
  else error.value='未找到对应原文，请刷新云图。'
}
function bind(add:(item:Binding)=>void) { void picker.value?.open({mode:'evidence',accept:add}) }
function repaired() {
  emit('repaired')
  void reload()
}
</script>

<template>
  <section class="knowledge" aria-label="知识云图工作区">
    <div class="top">
      <button @click="emit('back')"><ArrowLeft/>返回笔记</button>
      <div class="brandmark"><Network/>知识云图</div>
      <span class="counts">{{ points.length }} 个知识点 · {{ points.filter(p=>p.lit).length }} 个已点亮</span>
      <button v-if="(current || selectedArea) && showList" class="panel-toggle" @click="showList=false"><FileText/>查看详情</button>
      <button v-else-if="current || selectedArea" class="panel-toggle" @click="focus"><Search/>知识点列表</button>
      <button class="icon" aria-label="刷新云图" title="刷新云图" :disabled="loading || busy" @click="reload"><RefreshCw/></button>
      <button class="primary" :disabled="locked" @click="edit?.open()"><Plus/>新建知识点</button>
    </div>
    <div v-if="pending || warning || error || message" class="banner" role="status">
      <span>{{ error || warning || (pending ? retry ? '未查到凭据，只能重试原操作。' : '知识点变更待核对。' : message) }}</span>
      <button v-if="pending" :disabled="busy" @click="reconcile">{{ retry?'重试原操作':'核对知识点变更' }}</button>
      <button v-else-if="error" :disabled="loading" @click="reload">重新读取</button>
      <button v-else aria-label="关闭提示" class="icon" @click="message=warning=''"><X/></button>
    </div>
    <div v-if="rejected" class="rejected">
      <label>未提交的知识点内容，请在离开前复制留存<textarea readonly :value="rejected" rows="4" @focus="($event.target as HTMLTextAreaElement).select()"></textarea></label>
      <button @click="rejected=''">收起并清除</button>
    </div>
    <div class="board" :class="{ 'show-list':showList }">
      <div class="catalog">
        <label class="filter"><Search/><input ref="input" type="search" v-model="query" placeholder="搜索知识点与笔记" aria-label="查找知识点" @keydown.enter="firstMatch"></label>
        <div class="items">
          <button v-for="point in shown.slice(0,limit)" :key="point.id" :aria-current="point.id===selected" :title="point.name" :aria-label="'查看知识点：'+point.name" @click="choose(point.id)">
            <i class="dot" :class="{on:point.lit}"/><span>{{ point.name }}</span>
          </button>
          <button v-if="shown.length>limit" class="more" @click="limit+=80">更多知识点 · {{ shown.length-limit }}</button>
          <p v-if="!shown.length && !loading">{{ query?'没有匹配的知识点':'还没有知识点' }}</p>
          <div v-if="hits.length" class="results">
            <small>已保存的笔记</small>
            <button v-for="(hit,i) in hits" :key="i" @click="emit('document',{...hit,query:query.trim()})">
              <span>{{ hit.title }}<small>{{ hit.snippet || '标题命中' }}</small></span>
            </button>
          </div>
          <small v-if="status">{{ status }}</small>
        </div>
      </div>
      <div class="map">
        <PointMap ref="map" :points="points" :selected="selected" :selected-area="selectedArea?.id" :tree="tree" :matches="matches"
          :local-count="local?.size || 0" @select="choose" @select-area="chooseArea" @level="layer=$event" @trace="edges=>trace?.open(edges)"/>
        <div v-if="!points.length && !hasPinnedIslands" class="empty-map">
          <template v-if="loading || error">{{ loading?'正在读取知识点…':'暂时无法读取知识点' }}</template>
          <template v-else>
            <Network/>
            <h2>从一个问题开始</h2>
            <p>用灰点记下疑问。想通后，绑定笔记里的解释，再亲手点亮它。</p>
            <button :disabled="locked" @click="edit?.open()"><Plus/>记录第一个问题</button>
          </template>
        </div>
      </div>
      <div v-if="current" class="details" :key="current.id" aria-label="知识点详情">
        <div class="line">
          <i class="dot" :class="{on:current.lit}"/>{{ current.lit?'亮点':'灰点' }}
          <button class="icon" aria-label="关闭详情" @click="choose()"><X/></button>
        </div>
        <h2>{{ current.name }}</h2>
        <p class="sub">{{ home }}</p>
        <p v-if="current.aliases.length" class="aliases">别名：{{ current.aliases.join('、') }}</p>
        <p v-if="current.question" class="question">{{ current.question }}</p>
        <div class="actions">
          <button :disabled="locked" @click="edit?.open(current)"><Pencil/>编辑知识点</button>
          <button :disabled="locked || points.length<2" @click="edit?.open(current,true)"><GitMerge/>合并</button>
        </div>
        <h3>原文依据 <span>{{ current.bindings.length }}</span></h3>
        <p v-if="!current.bindings.length" class="sub">暂无原文，可在编辑时绑定已保存的页面或片段。</p>
        <p v-if="layer==='excerpt' && preview && !snippet" class="broken">指定的摘录已失效，请重新选择依据。</p>
        <div v-for="item in current.bindings" :key="item.anchor || item.note" class="binding">
          <template v-if="item.state==='ok'">
            <strong>{{ bindingLabel(item) }}</strong>
            <div class="source-actions">
              <button :aria-label="'打开原文：'+item.title" :disabled="loading" @click="read(item)">
                <ArrowUpRight/>打开原文
              </button>
              <button v-if="item!==snippet" @click="peek(item)">摘录</button>
            </div>
            <div v-if="item===snippet" class="snippet">
              <p>{{ excerpt || excerptIssue || '正在读取摘录…' }}</p>
            </div>
          </template>
          <div v-else class="broken">{{ item.title }} · {{ item.state==='deleted'?'已移入回收站':item.state==='unresolved'?'待定位':'依据缺失' }}
            <button v-if="item.anchor && item.state!=='deleted'" @click="picker?.open({mode:'repair',id:item.note,anchor:item.anchor})">重新定位</button>
          </div>
        </div>
        <h3>引用 <span>{{ current.references.length }}</span></h3>
        <p v-if="!current.references.length" class="sub">暂无显式引用</p>
        <template v-for="(link,i) in current.references" :key="i">
          <p v-if="link.target===current.id" class="sub">内部线索 · {{ link.context }}</p>
          <button v-else class="source" @click="choose(link.target)"><Link2/><span>{{ byId.get(link.target)?.name }}<small>{{ link.context }}</small></span></button>
          <button v-if="link.evidence" class="trail" @click="follow({source:current.id,link})"><FileText/>查看这条引用的出处</button>
        </template>
        <h3 v-if="incoming.length">被引用 <span>{{ incoming.length }}</span></h3>
        <button v-for="(item,i) in incoming" :key="i" class="source" @click="choose(item.id)"><Link2/><span>{{ item.name }}<small>{{ item.context }}</small></span></button>
        <div v-if="current.visits" class="stats">
          <div><Clock3/>{{ current.visits.count }} 次访问 · 约 {{ current.visits.seconds }} 秒</div>
          <small>最近访问 {{ current.visits.lastAt.slice(0,16) }}</small>
        </div>
      </div>
      <div v-else-if="selectedArea" class="details" :key="'area-'+selectedArea.id" aria-label="岛屿详情">
        <div class="line">
          <span>{{ selectedArea.id===selectedArea.region ? '领域母岛' : '方向子岛' }} · {{ selectedArea.members.length ? selectedArea.members.length+' 个知识点' : '空岛' }}</span>
          <button class="icon" aria-label="关闭详情" @click="selectedArea=undefined"><X/></button>
        </div>
        <h2>{{ selectedArea.name }}</h2>
        <p class="sub">{{ tree.path(selectedArea.id).map(n=>n.title).join(' / ') }}</p>
        <p class="question">这个岛还没有知识点。你可以直接在此岛新建知识点，或在对应页面中写作后从正文收为知识点。</p>
        <div class="actions">
          <button :disabled="locked" @click="edit?.open(undefined,false,{home:selectedArea.id})"><Plus/>在此岛新建知识点</button>
          <button @click="openAreaPage(selectedArea)"><ArrowUpRight/>打开对应页面</button>
        </div>
      </div>
    </div>
    <TraceDialog ref="trace" :by-id="byId" @select="choose" @read="follow" @active="tracing=$event"/>
    <PointDialog ref="edit" :model="model" :tree="tree" @active="editing=$event" @saved="saved" @bind="bind"/>
    <ReferenceDialog ref="picker" :tree="tree" @active="picking=$event" @repaired="repaired"/>
  </section>
</template>

<style scoped>
.knowledge { display:flex; flex-direction:column; width:100%; height:100%; color:var(--ink); background:var(--mc-paper,white) }
.top,.brandmark,.line,.actions,.filter,.banner,.stats div { display:flex; align-items:center; gap:8px }
.top { height:52px; flex:none; border-bottom:1px solid var(--line); padding:0 14px; gap:12px }
.top>button:first-child { color:var(--accent) }
.panel-toggle { display:none }
.brandmark { font-size:17px; font-weight:650; margin-right:auto; padding-left:16px; border-left:1px solid var(--line) }
.brandmark svg { color:var(--accent); width:21px; height:21px }
.counts,.line,.stats,.sub,.aliases,small,.items p { color:var(--muted); font-size:13px; line-height:1.65 }
.banner { padding:6px 22px; color:var(--ink); background:var(--pale) }
.banner button { color:var(--accent) }
.rejected { padding:8px 20px; background:#fff8ee; font-size:13px; display:flex; align-items:center }
.rejected label { flex:1 }
.rejected textarea { display:block; width:100%; margin-top:5px; font:inherit; border:1px solid var(--line); padding:6px }
.board { position:relative; display:flex; min-height:0; flex:1 }
.map { position:relative; flex:1; min-width:0 }
.empty-map { position:absolute; top:45%; left:50%; transform:translate(-50%,-50%); width:min(320px,85%); text-align:center }
.empty-map>svg { color:var(--accent); height:40px; width:40px }
.empty-map h2 { margin:13px 0 7px; font-size:20px }
.empty-map p { line-height:1.8; color:var(--muted); margin-bottom:12px }
.empty-map button,.actions button:first-child { color:var(--accent); background:var(--pale) }
.catalog { display:flex; flex-direction:column; width:clamp(200px,19vw,280px); border-right:1px solid var(--line);
  background:var(--sidebar); padding:14px 12px }
.filter { border:1px solid var(--line); background:var(--mc-paper,white); padding:0 10px; color:var(--muted); border-radius:8px; flex:none }
.filter:focus-within { border-color:var(--accent) }
.filter input { border:0; padding:9px 0; min-width:0; flex:1; outline:0; background:transparent; color:var(--ink) }
.items { overflow:auto; margin-top:12px }
.items button { width:100%; height:34px; justify-content:flex-start; gap:10px }
.items button span { overflow:hidden; text-overflow:ellipsis }
.items button[aria-current=true] { background:var(--pale); color:var(--accent); font-weight:550 }
.results { border-top:1px solid var(--line); padding-top:12px; margin-top:8px }
.results button { height:auto; padding:7px; text-align:left }
.results small { display:block; white-space:nowrap; text-overflow:ellipsis; overflow:hidden; font-size:12px }
.binding { margin-top:12px; font-size:13px; line-height:1.65 }
.binding strong { font-weight:550 }
.source-actions { display:flex; gap:4px; margin:4px 0 0 -7px }
.source-actions button,.trail { color:var(--accent); font-size:13px; height:28px; padding-inline:7px }
.source-actions button:first-child { font-weight:550 }
.snippet { background:var(--sidebar); border-radius:6px; padding:9px 12px; margin-top:7px }
.snippet p { white-space:pre-wrap; line-height:1.75; max-height:160px; overflow:auto }
.items p { padding:16px; text-align:center }
.dot { background:#fffefa; width:10px; height:10px; border-radius:50%; border:2px solid #576166; flex:none }
.on { background:#1f5da3; border-color:#1f5da3 }
.details { width:clamp(286px,24vw,380px); overflow:auto; overflow-wrap:anywhere; padding:14px 18px;
  background:var(--mc-paper,white); border-left:1px solid var(--line) }
.line button { margin-left:auto }
.details h2 { font-size:21px; margin:5px 0 8px }
.details h3 { font-size:13px; line-height:1.6; font-weight:600; margin:21px 0 6px; padding-top:14px; border-top:1px solid var(--line) }
.details h3 span { font-weight:400; color:var(--muted); margin-left:5px }
.actions { margin-top:15px }
.question { margin-top:12px; line-height:1.75 }
.source { display:flex; gap:9px; width:100%; height:auto; padding:9px; justify-content:flex-start; text-align:left; white-space:normal }
.source span { min-width:0; overflow-wrap:anywhere }
.source svg { color:#ae402d }
small { display:block }
.broken { font-size:13px; color:#925124; line-height:1.7; background:#fff7ed; border-radius:6px; padding:7px 10px }
.broken button { height:27px; color:inherit; padding-inline:3px }
.stats { margin-top:24px }
.stats small { font-size:12px }
@media(max-width:990px) {
  /* Resize the map itself so its hit targets stay inside the visible canvas. */
  .board:not(.show-list):has(.details) .catalog,.board.show-list .details { display:none }
  .panel-toggle { display:flex; color:var(--accent) }
  .counts { display:none }
}
@media(max-width:650px) {
  .top { padding-inline:5px; gap:4px }
  .brandmark { display:none }
  .top button { padding-inline:6px }
  .top>button:first-child { margin-right:auto }
  .board { flex-direction:column }
  .catalog { width:100%; padding:8px; border:0; border-bottom:1px solid var(--line); max-height:32% }
  .details { width:100%; max-height:45%; border:0; border-top:1px solid var(--line) }
}
</style>
