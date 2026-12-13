<script setup lang="ts">
import { computed, onActivated, ref, watch } from 'vue'
import { ArrowLeft, ArrowUpRight, Clock3, FileText, GitMerge, Link2, LogOut, Network, Pencil, Plus, RefreshCw, Search, X } from '@lucide/vue'
import { account } from './access'
import PointDialog from './PointDialog.vue'
import PointMap from './PointMap.vue'
import ReferenceDialog from './ReferenceDialog.vue'
import { matchesPoint, type Binding, type PointState } from './points'
import type { PageTreeState } from './tree'
import { useVisits } from './visits'

const props = defineProps<{model:PointState; tree:PageTreeState; visible:boolean; selected?:string}>()
const emit = defineEmits<{back:[]; logout:[]; select:[id?:string]; read:[binding:Binding]; repaired:[]}>()
const {points,byId,version,busy,pending,retry,onlyInMemory,warning} = props.model
const current = computed(()=>byId.value.get(props.selected ?? ''))
const query = ref('')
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
const shown = computed(()=>points.value.filter(point=>matchesPoint(point,query.value)))
const incoming = computed(()=>points.value.flatMap(point=>point.id===props.selected ? [] :
  point.references.filter(r=>r.target===props.selected).map(r=>({id:point.id,name:point.name,context:r.context}))))

useVisits(()=>props.visible && account.value && !editing.value && !picking.value && !loading.value ? current.value?.id : undefined,'point')

let request = 0
async function reload() {
  const ticket = ++request
  error.value = message.value = ''
  loading.value = true
  try {
    await Promise.all([props.model.refresh(),props.tree.refresh()])
    if (ticket!==request) return
    if (props.selected && !current.value && !pending.value) {
      message.value='此知识点已合并或不存在，可按原名称查找。'
      emit('select')
    }
  } catch {
    if (ticket===request) error.value='无法更新云图。请检查连接后刷新。'
  } finally {
    if (ticket===request) loading.value=false
  }
}
watch(()=>props.visible,visible=>{ if (visible) void reload() },{immediate:true})
onActivated(()=>{ if (props.visible && !editing.value && !loading.value) void reload() })
function focus() { input.value?.select() }
defineExpose({focus})
function choose(id?:string) {
  message.value=''
  emit('select',id)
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
      const {name,question,lit,aliases,bindings,references} = command
      rejected.value = [name,question,lit?'亮点':'灰点',...aliases,
        ...bindings.map(b=>'原文：'+(props.tree.byId.value.get(b.note)?.title || b.note)+' · 修订 '+b.revision+
          (b.start!==undefined ? ' · 第 '+(b.start+1)+'–'+b.end+' 行' : b.anchor ? ' · '+b.anchor : '')),
        ...references.map(r=>(byId.value.get(r.target)?.name || r.target)+'：'+r.context)].filter(Boolean).join('\n')
    }
  }
}

async function read(binding:Binding) {
  const id=current.value?.id
  await reload()
  if (error.value || !props.visible || !id || id!==props.selected || editing.value) return
  const latest=current.value?.bindings.find(b=>b.note===binding.note && b.anchor===binding.anchor)
  if (!latest || latest.state!=='ok') {
    error.value='依据已变化，请重新核实原文。'
    return
  }
  emit('read',latest)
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
      <button class="icon" aria-label="刷新云图" title="刷新云图" :disabled="loading || busy" @click="reload"><RefreshCw/></button>
      <button class="primary" :disabled="locked" @click="edit?.open()"><Plus/>新建知识点</button>
      <button class="icon" :disabled="busy" aria-label="退出登录" title="退出登录" @click="emit('logout')"><LogOut/></button>
    </div>
    <div v-if="pending || warning || error || message" class="banner" role="status">
      <span>{{ error || warning || (pending ? retry ? '未查到凭据，只能重试原操作。' : '知识点变更待核对。' : message) }}</span>
      <span v-if="onlyInMemory">核对记录仅在当前窗口，暂勿刷新。</span>
      <button v-if="pending" :disabled="busy" @click="reconcile">{{ retry?'重试原操作':'核对知识点变更' }}</button>
      <button v-else-if="error" :disabled="loading" @click="reload">重新读取</button>
      <button v-else aria-label="关闭提示" class="icon" @click="message=warning=''"><X/></button>
    </div>
    <div v-if="rejected" class="rejected">
      <label>未提交的知识点内容，请在离开前复制留存<textarea readonly :value="rejected" rows="4" @focus="($event.target as HTMLTextAreaElement).select()"></textarea></label>
      <button @click="rejected=''">收起并清除</button>
    </div>
    <div class="board">
      <div class="catalog">
        <label class="filter"><Search/><input ref="input" type="search" v-model="query" placeholder="名称、别名或问题" aria-label="查找知识点" @keydown.enter="shown.length && choose(shown[0].id)"></label>
        <div class="items">
          <button v-for="point in shown" :key="point.id" :aria-current="point.id===selected" :title="point.name" :aria-label="'查看知识点：'+point.name" @click="choose(point.id)">
            <i class="dot" :class="{on:point.lit}"/><span>{{ point.name }}</span>
          </button>
          <p v-if="!shown.length && !loading">{{ query?'没有匹配的知识点':'还没有知识点' }}</p>
        </div>
      </div>
      <div class="map">
        <PointMap :points="points" :selected="selected" :tree="tree" :query="query" @select="choose"/>
        <div v-if="!points.length" class="empty-map">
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
        <p v-if="current.aliases.length" class="aliases">别名：{{ current.aliases.join('、') }}</p>
        <p v-if="current.question" class="question">{{ current.question }}</p>
        <div class="actions">
          <button :disabled="locked" @click="edit?.open(current)"><Pencil/>编辑知识点</button>
          <button :disabled="locked || points.length<2" @click="edit?.open(current,true)"><GitMerge/>合并</button>
        </div>
        <h3>原文依据 <span>{{ current.bindings.length }}</span></h3>
        <p v-if="!current.bindings.length" class="sub">暂无原文，可在编辑时绑定已保存的页面或片段。</p>
        <div v-for="item in current.bindings" :key="item.anchor || item.note">
          <button v-if="item.state==='ok'" class="source" :aria-label="'打开原文：'+item.title" :disabled="loading" @click="read(item)">
            <FileText/><span>{{ item.title }}<small>{{ item.anchor?'第 '+(item.start+1)+'–'+item.end+' 行':'整页' }}</small></span><ArrowUpRight/>
          </button>
          <div v-else class="broken">{{ item.title }} · {{ item.state==='deleted'?'已移入回收站':item.state==='unresolved'?'待定位':'依据缺失' }}
            <button v-if="item.anchor && item.state!=='deleted'" @click="picker?.open({mode:'repair',id:item.note,anchor:item.anchor})">重新定位</button>
          </div>
        </div>
        <h3>引用 <span>{{ current.references.length }}</span></h3>
        <p v-if="!current.references.length" class="sub">暂无显式引用</p>
        <template v-for="(link,i) in current.references" :key="i">
          <p v-if="link.target===current.id" class="sub">内部线索 · {{ link.context }}</p>
          <button v-else class="source" @click="choose(link.target)"><Link2/><span>{{ byId.get(link.target)?.name }}<small>{{ link.context }}</small></span></button>
        </template>
        <h3 v-if="incoming.length">被引用 <span>{{ incoming.length }}</span></h3>
        <button v-for="(item,i) in incoming" :key="i" class="source" @click="choose(item.id)"><Link2/><span>{{ item.name }}<small>{{ item.context }}</small></span></button>
        <div v-if="current.visits" class="stats">
          <div><Clock3/>{{ current.visits.count }} 次访问 · 约 {{ current.visits.seconds }} 秒</div>
          <small>最近访问 {{ current.visits.lastAt.slice(0,16) }}</small>
        </div>
      </div>
    </div>
    <PointDialog ref="edit" :model="model" @active="editing=$event" @saved="saved" @bind="bind"/>
    <ReferenceDialog ref="picker" :tree="tree" @active="picking=$event" @repaired="repaired"/>
  </section>
</template>

<style scoped>
.knowledge { display:flex; flex-direction:column; width:100%; height:100%; color:var(--ink); background:white }
.top,.brandmark,.line,.actions,.filter,.banner,.stats div { display:flex; align-items:center; gap:8px }
.top { height:62px; flex:none; border-bottom:1px solid var(--line); padding:0 18px; gap:12px }
.top>button:first-child { color:#53647f }
.brandmark { font-size:17px; font-weight:650; margin-right:auto; padding-left:16px; border-left:1px solid var(--line) }
.brandmark svg { color:var(--accent); width:21px; height:21px }
.counts,.line,.stats,.sub,.aliases,small,.items p { color:var(--muted); font-size:13px; line-height:1.65 }
.banner { padding:6px 22px; color:#35588d; background:#f0f6ff }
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
.catalog { display:flex; flex-direction:column; width:clamp(200px,20vw,280px); border-right:1px solid var(--line); padding:16px 12px }
.filter { border:1px solid #dae1ec; padding:0 10px; color:var(--muted); border-radius:8px; flex:none }
.filter:focus-within { border-color:var(--accent) }
.filter input { border:0; padding:9px 0; min-width:0; flex:1; outline:0 }
.items { overflow:auto; margin-top:12px }
.items button { width:100%; height:38px; justify-content:flex-start; gap:10px }
.items button span { overflow:hidden; text-overflow:ellipsis }
.items button[aria-current=true] { background:var(--pale); color:var(--accent); font-weight:550 }
.items p { padding:16px; text-align:center }
.dot { background:#f3f6fa; width:10px; height:10px; border-radius:50%; border:2px solid #98a3b5; flex:none }
.on { background:var(--accent); border-color:var(--accent) }
.details { width:clamp(286px,25vw,380px); overflow:auto; overflow-wrap:anywhere; padding:16px 22px;
  background:white; border-left:1px solid var(--line) }
.line button { margin-left:auto }
.details h2 { font-size:21px; margin:5px 0 8px }
.details h3 { font-size:13px; line-height:1.6; font-weight:600; margin:21px 0 6px; padding-top:14px; border-top:1px solid var(--line) }
.details h3 span { font-weight:400; color:var(--muted); margin-left:5px }
.actions { margin-top:15px }
.question { margin-top:12px; line-height:1.75 }
.source { display:flex; gap:9px; width:100%; height:auto; padding:9px; justify-content:flex-start; text-align:left; white-space:normal }
.source span { min-width:0; overflow-wrap:anywhere }
.source svg { color:#6384bb }
.source svg:last-child { margin-left:auto }
small { display:block }
.broken { font-size:13px; color:#925124; line-height:1.7; background:#fff7ed; border-radius:6px; padding:7px 10px }
.broken button { height:27px; color:inherit; padding-inline:3px }
.stats { margin-top:24px }
.stats small { font-size:12px }
@media(max-width:900px) {
  .details { position:absolute; right:0; inset-block:0; box-shadow:-4px 0 16px #2538550c }
  .counts { display:none }
}
@media(max-width:650px) {
  .top { padding-inline:5px; gap:4px }
  .brandmark { display:none }
  .top>button:first-child { margin-right:auto }
  .board { flex-direction:column }
  .catalog { width:100%; padding:8px; border:0; border-bottom:1px solid var(--line); max-height:32% }
  .details { width:100% }
}
</style>
