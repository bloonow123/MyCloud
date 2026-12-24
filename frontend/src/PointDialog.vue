<script setup lang="ts">
import { computed, nextTick, onActivated, onDeactivated, ref, shallowRef } from 'vue'
import { ArrowRight, FilePlus2, X } from '@lucide/vue'
import { bindingLabel, putPoint, type Binding, type PointDraft, type KnowledgePoint, type MergePreview, type PointChange, type PointState } from './points'
import { desktopCall, desktopLibrary } from './desktop/api'

export type PointSeed = {
  name?: string
  binding?: Binding | null
  notice?: string
}

const props = defineProps<{model:PointState}>()
const emit = defineEmits<{
  active:[value:boolean]; saved:[id:string]; bind:[add:(binding:Binding)=>void,current?:Binding]
}>()
const {points,byId,version,busy,submit,pending} = props.model
const modal = ref<HTMLDialogElement>()
const editing = ref(false)
const original = shallowRef<KnowledgePoint>()
const draft = ref<PointDraft>()
const base = ref(0)
const error = ref('')
const notice = ref('')
const merging = ref(false)
const target = ref('')
const preview = shallowRef<MergePreview>()
const loading = ref(false)
const confirming = ref(false)
const keepEditing = ref<HTMLButtonElement>()
const nameInput = ref<HTMLInputElement>()
let initial = ''
let generation = 0

const others = computed(()=>points.value.filter(p=>p.id!==draft.value?.id))
const heading = computed(()=>merging.value ? '合并知识点' : original.value ? '编辑知识点' : '新建知识点')
const existing=computed(()=>points.value.find(p=>p.id!==draft.value?.id && p.name===draft.value?.name.trim()))
const attachGrey=computed(()=>!original.value && draft.value?.binding && existing.value && !existing.value.binding)
const stale = computed(()=>version.value!==base.value && editing.value)
const detaching = computed(()=>{
  const point=original.value, next=draft.value?.binding
  if (!point?.binding || merging.value || !draft.value) return
  const {note,revision}=point.binding
  const lines=point.references.filter(({line})=>
    next?.note!==note || line<next.start || line>=next.end).map(link=>link.line)
  if (lines.length) return {note,revision,lines}
})

async function open(point?:KnowledgePoint,merge=false,seed?:PointSeed) {
  if (editing.value || pending.value || busy.value) return
  original.value = point
  draft.value = point ? {id:point.id,name:point.name,description:point.description,binding:point.binding} : {
    id:crypto.randomUUID(),name:seed?.name ?? '',description:'',binding:seed?.binding ?? null,
  }
  initial = JSON.stringify(draft.value)
  confirming.value = false
  base.value = version.value
  merging.value = merge
  preview.value = undefined
  target.value = error.value = ''
  notice.value = point ? '' : (seed?.notice ?? '')
  editing.value = true
  emit('active',true)
  await nextTick()
  if (desktopLibrary.value) modal.value?.showModal()
}
defineExpose({open})

function close() {
  generation++
  editing.value = loading.value = false
  draft.value = undefined
  confirming.value = false
  initial = ''
  modal.value?.close()
  emit('active',false)
}
// Check only on Escape or ×, not on every edit to a long list of references.
async function requestClose() {
  if (busy.value) return
  if (merging.value || JSON.stringify(draft.value)===initial) return close()
  confirming.value=!confirming.value
  await nextTick()
  if (confirming.value) keepEditing.value?.focus()
  else nameInput.value?.focus()
}
onDeactivated(()=>modal.value?.close())
onActivated(()=>{ if (editing.value && !modal.value?.open) modal.value?.showModal() })

function bind() {
  const form = draft.value!
  emit('bind', item=>{
    if (draft.value!==form) return
    error.value = ''
    form.binding = item
  },form.binding ?? undefined)
}

async function review() {
  const ticket = ++generation
  const id = draft.value!.id
  preview.value = undefined
  error.value = ''
  loading.value = !!target.value
  if (!target.value) return
  try {
    const data=await desktopCall<MergePreview>(desktopLibrary.value,'points.preview',{id,target:target.value})
    if (ticket!==generation) return
    if (data.version!==base.value || data.id!==id || data.target!==target.value) {
      throw new Error('知识点已变化，请刷新后重试。')
    }
    preview.value=data
  } catch(e) {
    if (ticket===generation) error.value=e instanceof Error && e.name==='Error' ? e.message : '未能核对合并影响。'
  } finally { if (ticket===generation) loading.value=false }
}

async function save() {
  const form = draft.value
  if (!form || busy.value || stale.value) return
  let command:PointChange
  if (merging.value) {
    if (!preview.value) return
    command = {action:'merge',id:form.id,target:target.value,token:preview.value.token}
  } else {
    if (existing.value) {
      if (!attachGrey.value) return
      command=putPoint({...existing.value,binding:form.binding})
    } else command=putPoint(form,detaching.value)
  }
  error.value = ''
  try {
    const result = await submit(command,base.value)
    if (result || pending.value) close()
    if (result) emit('saved',result.id)
  } catch(e) {
    error.value = e instanceof Error && e.name==='Error' ? e.message : '未能保存，已保留填写内容。'
    if (merging.value) preview.value=undefined
  }
}
</script>

<template>
  <dialog ref="modal" :aria-label="heading" @cancel.prevent="requestClose">
    <div v-if="confirming" class="card">
      <h2>放弃未保存的知识点修改？</h2>
      <p>这次填写的内容还没有保存，关闭后无法恢复。</p>
      <div class="row">
        <button class="danger" @click="close">放弃修改</button>
        <button ref="keepEditing" class="primary" @click="requestClose">继续编辑</button>
      </div>
    </div>
    <form v-if="draft" v-show="!confirming" class="card" @submit.prevent="save">
      <button class="icon close" type="button" aria-label="关闭知识点编辑" :disabled="busy" @click="requestClose"><X/></button>
      <h2>{{ heading }}</h2>
      <div class="fields"><fieldset :disabled="busy">
        <template v-if="merging">
          <p>将「{{ draft.name }}」并入另一个知识点。旧引用跟随保留的知识点，访问记录合并。合并后不能直接撤销。</p>
          <label>并入目标
            <select v-model="target" required @change="review">
              <option disabled value="">选择要保留的知识点</option>
              <option v-for="other in others" :key="other.id" :value="other.id">{{ other.name }}</option>
            </select>
          </label>
          <p v-if="loading">核对原文与引用中…</p>
          <div v-if="preview" class="summary">
            <strong>{{ draft.name }} <ArrowRight/> {{ byId.get(target)?.name }}</strong>
            <p>{{ preview.binding ? '合并后原文：'+bindingLabel(preview.binding) : '合并后暂无原文' }}</p>
            <p v-if="preview.description">保留简介：{{ preview.description }}</p>
            <p>引用 {{ preview.outgoing }} 处 · 被引用 {{ preview.incoming }} 处</p>
            <p v-if="preview.droppedBinding" role="alert">两个知识点都有原文，只保留并入目标的绑定。其他页面正文不会删除，但原引用起点可能失效。</p>
          </div>
          <button v-if="error && target && !stale" type="button" @click="review">重新核对</button>
        </template>
        <template v-else>
          <p v-if="notice" class="seed-notice">{{ notice }}</p>
          <label>名称<input ref="nameInput" v-model="draft.name" aria-label="知识点名称" autofocus required maxlength="120" placeholder="例如：HTTPS 身份验证"></label>
          <label v-if="!attachGrey">简介（可选）<input v-model="draft.description" maxlength="500" placeholder="一句话说明这个知识点"></label>
          <p v-if="attachGrey" class="seed-notice">已有同名灰点，关联原文后会点亮它，保留已有简介和引用。{{ existing?.description }}</p>
          <p v-else-if="existing" role="alert">此名称已有知识点，请换用其他名称。</p>
          <div class="group">
            <strong>原文依据</strong>
            <button type="button" @click="bind"><FilePlus2/>{{ draft.binding ? '调整原文范围' : '绑定原文' }}</button>
          </div>
          <div v-if="draft.binding" class="source">
            <span>{{ bindingLabel(draft.binding) }} · {{ draft.binding.state==='ok' ? '亮点' : '原文不可用' }}</span>
            <button type="button" aria-label="移除原文绑定" @click="draft.binding=null"><X/>解除绑定</button>
          </div>
          <p v-else>没有原文的知识显示为岛外灰点，绑定已保存的原文后自动点亮。</p>
          <p v-if="detaching" class="seed-notice">
            「{{ original?.binding?.title }}」第 {{ [...new Set(detaching.lines)].map(line=>line+1).join('、') }} 行的
            {{ detaching.lines.length }} 处引用将停止连线，正文保留，可在云图中核对。</p>
        </template>
      </fieldset></div>
      <p v-if="error || stale" role="alert">{{ error }}{{ stale ? ' 知识点已更新，已保留填写内容。请核对后重新打开。' : '' }}</p>
      <div class="row">
        <button type="button" @click="close" :disabled="busy">取消</button>
        <button class="primary" type="submit" :disabled="busy || stale || (merging ? !preview : !draft.name.trim() || (!!existing && !attachGrey))">
          {{ busy ? '正在保存…' : merging ? '确认合并' : detaching ? '确认调整原文' : attachGrey ? '关联已有灰点' : '保存知识点' }}
        </button>
      </div>
    </form>
  </dialog>
</template>

<style scoped>
dialog { width:min(580px,94vw); background:var(--mc-paper,white) }
.card { max-width:none; max-height:88dvh; box-sizing:border-box; background:inherit }
form.card { display:flex; flex-direction:column; overflow:hidden }
.fields { flex:1 1 auto; min-height:0; overflow:auto; margin:0 -7px; padding:4px 7px }
fieldset { border:0; padding:0; margin:0; min-width:0 }
label, strong { font-weight:550; font-size:13px; color:var(--ink) }
label, strong { display:block }
label + label { margin-top:12px }
input,select { box-sizing:border-box; width:100%; min-width:0; border:1px solid var(--line);
  background:white; border-radius:7px; padding:8px 10px; font:inherit; font-size:14px; font-weight:400; color:var(--ink); outline-color:var(--accent) }
label input,label select { margin-top:6px; display:block }
.source,.group { display:flex; gap:8px; align-items:center }
.source,.group { justify-content:space-between }
.group { margin:14px 0 7px; border-top:1px solid var(--line); padding-top:10px }
.group button { color:var(--accent); background:var(--pale) }
small,.source { color:var(--muted); overflow-wrap:anywhere }
.summary { border-radius:9px; padding:12px; background:var(--sidebar); margin:12px 0; overflow-wrap:anywhere }
.summary p { margin:5px 0 0 }
.summary svg { vertical-align:middle }
.seed-notice { margin:0 0 10px; padding:7px 10px; border-radius:7px; background:var(--pale); color:var(--accent); font-size:13px; line-height:1.6 }
[role=alert] { color:#ad4a24; margin-top:10px }
</style>
