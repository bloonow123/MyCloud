<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, watch } from 'vue'
import { ArrowLeft, ArrowUpRight, Check, FileText, Link2, ListTree, Network, Pencil, Plus, Search, X } from '@lucide/vue'
import { call, errorMessage, type Library, type Location, type Place, type Point, type Todos } from './desktop/api'
import type { Citation, Layer } from './citations'
import { isLit, mapPoints, type KnowledgePoint } from './points'
import PointMap from './PointMap.vue'
import TraceDialog from './TraceDialog.vue'

const props=defineProps<{visible:boolean; library:Library; points:Point[]; refreshKey:number}>()
const emit=defineEmits<{back:[]; open:[place:Place]; search:[full:boolean]; warn:[message:string]}>()
const map=ref<InstanceType<typeof PointMap>>()
const trace=ref<InstanceType<typeof TraceDialog>>()
const selected=ref<string>()
const areaId=ref<string>()
const layer=ref<Layer>('region')
const showList=ref(false)
const limit=ref(80)
const todoOnly=ref(false)
const todos=shallowRef<Todos>()
const todoError=ref('')
const saving=ref(false)
const modal=ref<HTMLDialogElement>()
const edit=shallowRef<{base:Todos;index?:number;remove:boolean}>()
const draft=ref('')
const editError=ref('')
let todoRequest=0
async function readTodos() {
  if (!props.visible || saving.value) return
  const ticket=++todoRequest
  try {
    const result=await call<Todos>(props.library.session,'read_todos')
    if (ticket!==todoRequest) return
    if (!todos.value || todos.value.version!==result.version) todos.value=result
    todoError.value=''
  } catch(e) {
    if (ticket!==todoRequest) return
    todoError.value=errorMessage(e)
  }
}
watch([()=>props.visible,()=>props.refreshKey,()=>props.library.session],readTodos,{immediate:true})

async function openTodo(index?:number,remove=false) {
  const base=todos.value
  if (!base || todoError.value || saving.value) return
  edit.value={base,index,remove}
  draft.value=index===undefined?'':base.items[index]
  editError.value=''
  await nextTick()
  modal.value?.showModal()
}
function closeTodo() {
  if (saving.value) return
  modal.value?.close()
  edit.value=undefined
}
async function saveTodo() {
  const operation=edit.value
  if (saving.value || !operation || todoError.value) return
  const {base,index,remove}=operation
  if (base.version!==todos.value?.version) return
  const name=draft.value.trim()
  if (!remove && !name) return
  const items=base.items.slice()
  if (index===undefined) items.push(name)
  else if (remove) items.splice(index,1)
  else items[index]=name
  editError.value=''
  saving.value=true
  ++todoRequest
  try {
    todos.value=await call<Todos>(props.library.session,'write_todos',{items,version:base.version})
    await nextTick()
    if (remove) choose()
    else {
      const at=index ?? items.length-1
      choose(points.value.find(p=>!isLit(p) && p.todo===at)?.id)
    }
    modal.value?.close()
    edit.value=undefined
  } catch(e) {
    editError.value=errorMessage(e)
  } finally {
    saving.value=false
    // This also checks for edits made between the write and its response.
    void readTodos()
  }
}

// While the map is hidden, keep its viewport and last projection. A sequence
// of saves during writing needs only one visual update when the map returns.
const points=shallowRef<KnowledgePoint[]>([])
const directories=shallowRef<string[]>([])
const versions=computed(()=>new Map(props.library.entries.map(e=>[e.path,e.version])))
watch([()=>props.visible,()=>props.points,todos],([visible,data,list])=>{
  if (visible) points.value=mapPoints(data,list?.items ?? [])
},{immediate:true})
watch([()=>props.visible,()=>props.library.entries],([visible,entries])=>{
  if (!visible) return
  directories.value=entries.filter(e=>e.dir && e.path.split('/',3).length<=2).map(e=>e.path)
},{immediate:true})
const byId=computed(()=>new Map(points.value.map(p=>[p.id,p])))
const current=computed(()=>selected.value ? byId.value.get(selected.value) : undefined)
const listed=computed(()=>todoOnly.value?points.value.filter(p=>!isLit(p)):points.value)
const area=computed(()=>areaId.value ? map.value?.emptyArea(areaId.value) : undefined)
const areaArticles=computed(()=>area.value ? props.library.entries.filter(e=>!e.dir && e.path.startsWith(area.value!.id+'/')) : [])
const incoming=computed(()=>{
  const result:Citation[]=[]
  if (current.value && isLit(current.value)) for (const point of points.value) {
    for (const link of point.references) if (link.target===current.value.id) result.push({from:point.id,link})
  }
  return result
})
watch(current,p=>{ if (!p) selected.value=undefined })
watch(area,a=>{ if (!a) areaId.value=undefined })
watch(todoOnly,()=>limit.value=80)

function choose(id?:string) {
  showList.value=false
  areaId.value=undefined
  if (id && selected.value===id) map.value?.reveal(id)
  selected.value=id
}
function chooseArea(id?:string) {
  choose()
  areaId.value=id
}
function read(path:string,version:string|null|undefined,line?:number) {
  // The tree can arrive before the new graph. Never attach a new version
  // to a stale line just because the file path has not changed.
  if (!version || versions.value.get(path)!==version) return emit('warn','无法核对当前文件，请刷新后重试。')
  emit('open',{path,line,version})
}
function follow({from,link}:Citation) {
  const source=byId.value.get(from)
  if (!source || !isLit(source) || !source.references.some(r=>r.line===link.line && r.target===link.target)) {
    return emit('warn','引用已变化，请重新核对出处。')
  }
  read(source.path,source.version,link.line)
}
const excerpt=ref('')
const excerptIssue=ref('')
watch([current,layer,()=>props.visible,()=>props.library.generation],async ([point,level,visible],_,cleanup)=>{
  excerpt.value=excerptIssue.value=''
  if (!visible || level!=='point' || !point || !isLit(point)) return
  let obsolete=false
  cleanup(()=>{obsolete=true})
  const {path,name,line}=point
  try {
    const result=await call<Location>(props.library.session,'locate',{path,point:name})
    if (obsolete) return
    if (result.version!==point.version || result.version!==versions.value.get(path) || result.path!==path || result.line!==line) {
      throw new Error('原文位置已变化，请等待索引更新。')
    }
    excerpt.value=result.excerpt || '范围内暂无正文。'
  } catch(e) {
    if (!obsolete) excerptIssue.value=errorMessage(e)
  }
})
</script>

<template>
  <section class="knowledge" aria-label="知识云图工作区">
    <div class="top">
      <button @click="emit('back')"><ArrowLeft/>返回文章</button>
      <div class="brandmark"><Network/>知识云图</div>
      <span class="counts">{{ points.length-(todos?.items.length ?? 0) }} 个知识点 · {{ todos?.items.length ?? 0 }} 个待办</span>
      <button v-if="current || area" class="panel-toggle" @click="showList=!showList"><ListTree/>{{ showList?'查看详情':'知识点列表' }}</button>
      <button title="快速打开 (Ctrl+P)" @click="emit('search',false)"><Search/>快速打开</button>
      <button title="全文搜索 (Ctrl+Shift+F)" @click="emit('search',true)"><FileText/>全文搜索</button>
      <button class="primary" :disabled="!todos || !!todoError || saving" @click="openTodo()"><Plus/>新建灰点</button>
    </div>
    <div v-if="todoError" class="banner" role="alert">
      {{ todoError }}<button @click="readTodos">重新读取待办</button>
    </div>
    <div v-if="!library.generation || library.errors.length" class="banner" role="status">
      {{ library.generation ? '部分文章未能读取，云图仅包含已核对的内容。' : '正在读取文章，云图将在索引完成后更新。' }}
    </div>
    <div class="board" :class="{'show-list':showList}">
      <div class="catalog">
        <div class="list-mode">
          <button :aria-pressed="!todoOnly" @click="todoOnly=false">全部</button>
          <button :aria-pressed="todoOnly" @click="todoOnly=true">灰点待办</button>
        </div>
        <div class="items">
          <button v-for="point in listed.slice(0,limit)" :key="point.id" :aria-current="point.id===selected"
            :title="isLit(point) ? point.path : point.name" :aria-label="(isLit(point)?'查看知识点：':'查看灰点：')+point.name"
            @click="choose(point.id)">
            <i class="dot" :class="{on:isLit(point)}"/>
            <span>{{ point.name }}<small v-if="isLit(point)">{{ point.path }}</small></span>
          </button>
          <button v-if="listed.length>limit" class="more" @click="limit+=80">显示更多 · 还有 {{ listed.length-limit }} 项</button>
          <p v-if="!listed.length">{{ todoOnly?'还没有待办':'还没有知识点' }}</p>
        </div>
      </div>
      <div class="map">
        <PointMap ref="map" :points="points" :directories="directories" :selected="selected" :selected-area="area?.id"
          @select="choose" @select-area="chooseArea" @level="layer=$event" @trace="edges=>trace?.open(edges)"/>
        <div v-if="!points.length && !directories.length && library.generation" class="empty-map">
          <Network/><h2>从原文开始</h2>
          <p>在文章中选取内容收为知识点，保存后就会出现在这里。还没有原文的问题可以先记作灰点。</p>
          <button @click="emit('back')"><ArrowLeft/>返回文章</button>
        </div>
      </div>
      <div v-if="current" class="details" :key="current.id" aria-label="知识点详情">
        <div class="line">
          <i class="dot" :class="{on:isLit(current)}"/>{{ isLit(current)?'知识点':'灰点 · 待办' }}
          <button class="icon" aria-label="关闭详情" @click="choose()"><X/></button>
        </div>
        <h2>{{ current.name }}</h2>
        <template v-if="isLit(current)">
          <p class="sub">{{ current.path }} · 第 {{ current.line }}–{{ current.endLine }} 行</p>
          <button class="open-source" @click="read(current.path,current.version,current.line)"><ArrowUpRight/>打开原文</button>
          <div v-if="layer==='point'" class="snippet"><p>{{ excerpt || excerptIssue || '正在读取摘录…' }}</p></div>
          <h3>引用了 <span>{{ current.references.length }}</span></h3>
          <p v-if="!current.references.length" class="sub">在知识点原文中插入知识引用，保存后可在此查看。</p>
          <template v-for="(link,i) in current.references" :key="i">
            <button class="source" @click="choose(link.target)"><Link2/><span>{{ byId.get(link.target)?.name }}</span></button>
            <button class="trail" @click="follow({from:current.id,link})"><FileText/>查看出处 · 第 {{ link.line }} 行</button>
          </template>
          <h3 v-if="incoming.length">被引用 <span>{{ incoming.length }}</span></h3>
          <template v-for="(item,i) in incoming" :key="i">
            <button class="source" @click="choose(item.from)"><Link2/><span>{{ byId.get(item.from)?.name }}</span></button>
            <button class="trail" @click="follow(item)"><FileText/>查看出处 · 第 {{ item.link.line }} 行</button>
          </template>
        </template>
        <template v-else>
          <p class="sub">独立待办，不写入文章。完成后可从待办中移除。</p>
          <div class="todo-actions">
            <button :disabled="!!todoError || saving" @click="openTodo(current.todo)"><Pencil/>编辑灰点</button>
            <button :disabled="!!todoError || saving" @click="openTodo(current.todo,true)"><Check/>完成待办</button>
          </div>
        </template>
      </div>
      <div v-else-if="area" class="details" :key="area.id" aria-label="岛屿详情">
        <div class="line">{{ area.id===area.region?'领域':'方向' }}
          <button class="icon" aria-label="关闭详情" @click="choose()"><X/></button>
        </div>
        <h2>{{ area.name }}</h2>
        <p class="sub">{{ area.id }} 目录下还没有知识点。{{ areaArticles.length?'可从已有文章中选取原文。':'' }}</p>
        <button class="source" v-for="entry in areaArticles" :key="entry.path" @click="read(entry.path,entry.version)">
          <FileText/><span>{{ entry.path }}</span>
        </button>
      </div>
    </div>
    <TraceDialog ref="trace" :by-id="byId" @select="choose" @read="follow"/>
    <dialog ref="modal" aria-label="灰点待办" @cancel.prevent="closeTodo">
      <form v-if="edit" class="card" @submit.prevent="saveTodo">
        <h2>{{ edit.remove?'完成待办？':edit.index===undefined?'新建灰点':'编辑灰点' }}</h2>
        <p v-if="edit.remove">从待办中移除「{{ draft }}」。文章和知识点不会改变。</p>
        <label v-else>待办名称<input v-model="draft" autofocus aria-label="待办名称" :disabled="saving"></label>
        <p v-if="todoError || edit.base.version!==todos?.version || editError" role="alert">
          {{ todoError || (edit.base.version!==todos?.version?'待办文件已变化。请保留所需内容，取消后重新打开。':editError) }}
        </p>
        <div class="row">
          <button type="button" :disabled="saving" @click="closeTodo">取消</button>
          <button class="primary" :disabled="saving || !!todoError || edit.base.version!==todos?.version || (!edit.remove && !draft.trim())">
            {{ edit.remove?'确认移除':'保存灰点' }}
          </button>
        </div>
      </form>
    </dialog>
  </section>
</template>

<style scoped>
.knowledge { display:flex; flex-direction:column; width:100%; height:100%; color:var(--ink); background:var(--mc-paper,white) }
.top,.brandmark,.line,.todo-actions,.list-mode,.banner { display:flex; align-items:center; gap:8px }
.top { height:52px; flex:none; border-bottom:1px solid var(--line); padding:0 14px; gap:12px }
.top>button:first-child { color:var(--accent) }
.panel-toggle { display:none }
.brandmark { font-size:17px; font-weight:650; margin-right:auto; padding-left:16px; border-left:1px solid var(--line) }
.brandmark svg { color:var(--accent); width:21px; height:21px }
.counts,.line,.sub,small,.items p { color:var(--muted); font-size:13px; line-height:1.65 }
.banner { padding:6px 22px; color:var(--ink); background:var(--pale) }
.banner button { color:var(--accent) }
.board { position:relative; display:flex; min-height:0; flex:1 }
.map { position:relative; flex:1; min-width:0 }
.empty-map { position:absolute; top:45%; left:50%; transform:translate(-50%,-50%); width:min(320px,85%); text-align:center }
.empty-map>svg { color:var(--accent); height:40px; width:40px }
.empty-map h2 { margin:13px 0 7px; font-size:20px }
.empty-map p { line-height:1.8; color:var(--muted); margin-bottom:12px }
.empty-map button,.todo-actions button:first-child { color:var(--accent); background:var(--pale) }
.catalog { display:flex; flex-direction:column; width:clamp(200px,19vw,280px); border-right:1px solid var(--line);
  background:var(--sidebar); padding:14px 12px }
.list-mode { background:var(--mc-paper); border-radius:8px; gap:2px; padding:3px }
.list-mode button { flex:1; font-size:13px; height:28px; color:var(--muted) }
.list-mode [aria-pressed=true] { color:var(--accent); background:var(--pale) }
.items { overflow:auto; margin-top:10px }
.items button { width:100%; min-height:36px; height:auto; padding:8px; text-align:left; justify-content:flex-start; gap:9px }
.items button span,.items button small { min-width:0; overflow:hidden; text-overflow:ellipsis }
.items button[aria-current=true] { background:var(--pale); color:var(--accent); font-weight:550 }
.items button small { font-size:11px; font-weight:400 }
.items .more { color:var(--accent); font-size:13px }
.open-source,.trail { color:var(--accent); font-size:13px; height:28px; padding-inline:7px }
.open-source { display:flex; margin:4px 0 0 -7px; font-weight:550 }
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
.todo-actions { margin-top:15px }
.card input { display:block; width:100%; margin-top:7px; padding:9px; border:1px solid var(--line); border-radius:7px; color:var(--ink); background:white; outline-color:var(--accent) }
.card [role=alert] { color:#a23625; margin-top:10px }
.card p { overflow-wrap:anywhere }
.source { display:flex; gap:9px; width:100%; height:auto; padding:9px; justify-content:flex-start; text-align:left; white-space:normal }
.source span { min-width:0; overflow-wrap:anywhere }
.source svg { color:#ae402d }
small { display:block }
@media(max-width:990px) {
  /* Resize the map itself so its hit targets stay inside the visible canvas. */
  .board:not(.show-list):has(.details) .catalog,.board.show-list .details { display:none }
  .panel-toggle { display:flex; color:var(--accent) }
  .counts { display:none }
  .top { gap:5px; padding:0 8px }
  .top button { padding-inline:8px }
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
