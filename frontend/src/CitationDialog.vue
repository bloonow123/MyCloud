<script setup lang="ts">
import { computed, nextTick, ref, shallowRef, watch } from 'vue'
import { ArrowRight, Link2, PanelsTopLeft, Plus, Search, X } from '@lucide/vue'
import { bindingLabel, isLit, matchesPoint, putPoint, type Binding, type KnowledgePoint, type PointState } from './points'
import { usePickerKeys } from './pickerKeys'

export type OriginChoice = {label:string; name:string; binding:Binding}
type Intent={
  candidates: KnowledgePoint[]
  choices: OriginChoice[]
  accept: (from:string,to:KnowledgePoint,embed:boolean)=>void
  current: ()=>boolean
}
const props=defineProps<{model:PointState}>()
const emit=defineEmits<{active:[open:boolean]}>()
const {busy,pending,points,submit,byId}=props.model
const modal=ref<HTMLDialogElement>()
const request=shallowRef<Intent>()
const origin=ref(''), choice=ref(0), name=ref('')
const query=ref('')
const embed=ref(false)
const error=ref('')
const search=ref<HTMLInputElement>()
const sourceName=ref<HTMLInputElement>()
const matches=computed(()=>{
  const term=query.value.trim()
  const candidates=points.value.filter(p=>matchesPoint(p,term))
  const exact=candidates.findIndex(p=>p.name===term)
  // Keep Enter aimed at another point unless this is the only or exact match.
  const first=exact>=0 ? exact : candidates.findIndex(p=>p.id!==origin.value)
  if (first>0) candidates.unshift(...candidates.splice(first,1))
  return candidates.slice(0,60)
})
const duplicate=computed(()=>points.value.find(p=>p.name===name.value.trim()))
const canCreate=computed(()=>query.value.trim() && !points.value.some(p=>p.name===query.value.trim()))
const {list,selected,resetSelection,onKey}=usePickerKeys(matches,target=>{
  if (target) insert(target)
})
watch([query,origin],resetSelection)

async function open(intent:Intent) {
  if (request.value || busy.value || pending.value) return
  request.value=intent
  error.value=query.value=''
  embed.value=false
  choice.value=0
  name.value=intent.choices[0]?.name ?? ''
  origin.value=intent.candidates.length===1 ? intent.candidates[0].id : ''
  emit('active',true)
  await nextTick()
  modal.value?.showModal()
  if (intent.choices.length) sourceName.value?.select()
  else if (origin.value) search.value?.focus()
}
defineExpose({open})
function close() {
  modal.value?.close()
  request.value=undefined
  emit('active',false)
}
function valid() {
  if (!request.value?.current()) {
    error.value='当前页面或光标已变化，请关闭后重新插入。'
    return false
  }
  return true
}
// A knowledge point is a separate, explicit commit. Never insert a marker at
// an old cursor on a delayed acknowledgement or a later retry.
async function create(binding:Binding|null) {
  if (busy.value || pending.value || !valid()) return
  const prior=binding && duplicate.value
  if (prior?.binding || !binding && !canCreate.value) return
  const draft=prior ? {...prior,binding} :
    {id:crypto.randomUUID(),name:binding ? name.value : query.value,description:'',binding}
  error.value=''
  try {
    const result=await submit(putPoint(draft))
    if (pending.value) return close()
    if (!result || !valid()) return
    const point=byId.value.get(result.id)
    if (!point) throw new Error('没有读到已保存的知识，请核对云图。')
    if (!binding) return insert(point)
    origin.value=point.id
    await nextTick()
    search.value?.focus()
  } catch(e) {
    error.value=e instanceof Error ? e.message : '知识保存失败，请重试。'
  }
}
function insert(target:KnowledgePoint) {
  const intent=request.value
  if (!intent || !origin.value || busy.value || pending.value || !valid()) return
  close()
  intent.accept(origin.value,target,embed.value)
}
</script>

<template>
  <dialog ref="modal" aria-label="引用知识" @cancel.prevent="!busy && close()">
    <section v-if="request" class="card">
      <button class="icon close" aria-label="关闭知识引用" :disabled="busy" @click="close"><X/></button>
      <h2>引用知识</h2>
      <form v-if="!request.candidates.length && !origin" @submit.prevent="create(request.choices[choice].binding)">
        <p>当前位置还没有知识点。先为这段原文建立引用起点。</p>
        <label>原文范围
          <select v-model="choice" :disabled="busy" @change="name=request.choices[choice].name">
            <option v-for="(entry,i) in request.choices" :value="i" :key="i">
              {{ entry.label }} · {{ bindingLabel(entry.binding) }}
            </option>
          </select>
        </label>
        <label>起点名称<input ref="sourceName" v-model="name" maxlength="120" :disabled="busy" required></label>
        <small v-if="duplicate?.binding" role="alert">已有同名知识，请另取名称。</small>
        <small v-else>起点将立即保存，取消后续插入不会删除它。</small>
        <div class="row">
          <button type="button" :disabled="busy" @click="close">取消</button>
          <button class="primary" :disabled="busy || !!duplicate?.binding || !name.trim()">{{ duplicate ? '关联灰点并继续' : '创建起点并继续' }}<ArrowRight/></button>
        </div>
      </form>
      <template v-else>
        <label v-if="request.candidates.length>1">引用起点
          <select v-model="origin" :disabled="busy" @change="search?.focus()">
            <option disabled value="">多个知识范围重叠，请选择起点</option>
            <option v-for="p in request.candidates" :key="p.id" :value="p.id">{{ p.name }} · {{ bindingLabel(p.binding!) }}</option>
          </select>
        </label>
        <p v-else>引用起点　<strong>{{ byId.get(origin)?.name }}</strong></p>
        <div class="mode">
          <button :disabled="busy" :aria-pressed="!embed" @click="embed=false"><Link2/>跳转链接</button>
          <button :disabled="busy" :aria-pressed="embed" @click="embed=true"><PanelsTopLeft/>动态嵌入</button>
        </div>
        <div class="find">
          <Search/><input ref="search" v-model="query" :disabled="!origin || busy" aria-label="引用终点" placeholder="搜索引用终点，或输入新灰点的名称" maxlength="120" @keydown="onKey">
        </div>
        <div ref="list" class="results" role="listbox" aria-label="选择引用终点">
          <button v-for="(p,i) in matches" :key="p.id" :disabled="busy || !origin" role="option"
            :aria-selected="selected===i" :aria-label="'引用终点：'+p.name+(p.id===origin?'（自引）':'')" @click="insert(p)">
            <i :class="{lit:isLit(p)}"></i>
            <span>{{ p.name }}<small>
              <template v-if="p.id===origin">自引，不画连线 · </template>
              {{ p.description || (p.binding ? bindingLabel(p.binding) : '暂无原文') }}
            </small></span>
          </button>
          <p v-if="origin && !matches.length">没有匹配的知识</p>
        </div>
        <button v-if="canCreate" class="create" :disabled="!origin || busy" @click="create(null)"><Plus/>创建灰点「{{ query.trim() }}」并引用</button>
        <small>新灰点立即保存；引用在按 Ctrl+S 后生效。{{ embed?'只展开一层，灰点绑定原文后可展开。':'' }}</small>
      </template>
      <p v-if="error" role="alert">{{ error }}</p>
    </section>
  </dialog>
</template>

<style scoped>
dialog { width:min(540px,94vw); background:var(--mc-paper,white) }
.card { max-width:none; max-height:88dvh; display:flex; flex-direction:column; overflow:auto; background:inherit; overflow-wrap:anywhere }
.card h2 { margin-bottom:6px }
label { display:block; font-size:13px; margin-bottom:12px }
select,input { display:block; width:100%; border:1px solid var(--line); border-radius:8px; padding:9px; color:inherit; background:white; outline-color:var(--accent); font:inherit; font-size:14px }
label :is(select,input) { margin-top:6px }
p { margin:8px 0 16px }
strong { color:var(--accent) }
small { color:var(--muted); font-size:12px; line-height:1.65; display:block }
.mode { display:flex; gap:6px; margin-bottom:12px }
[aria-pressed=true],.results button[aria-selected=true] { background:var(--pale); color:var(--accent) }
.find { position:relative }
.find svg { position:absolute; left:11px; top:10px; color:var(--muted); width:16px; height:16px }
.find input { padding-left:34px }
.results { overflow:auto; min-height:66px; max-height:36vh; margin:8px 0 }
.results button { display:flex; width:100%; padding:8px 10px; text-align:left; gap:12px; white-space:normal; height:auto; justify-content:flex-start }
.results span { min-width:0; overflow-wrap:anywhere }
i { width:10px; height:10px; border-radius:50%; box-shadow:inset 0 0 0 1.5px #687774; flex:none }
i.lit { background:#245fa0; box-shadow:none }
.create { margin:0 0 10px; color:var(--accent); justify-content:flex-start; height:auto; padding:6px 8px; white-space:normal; text-align:left }
[role=alert] { color:#ad4a24; margin-top:10px }
</style>
