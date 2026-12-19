<script setup lang="ts">
import { computed, nextTick, onActivated, onDeactivated, ref, shallowRef } from 'vue'
import { ArrowRight, FilePlus2, Plus, X } from '@lucide/vue'
import { bindingLabel, sameSource, type Binding, type KnowledgePoint, type MergePreview, type PointChange, type PointState } from './points'
import { desktopCall, desktopLibrary } from './desktop/api'
import type { PageTreeState } from './tree'

export type PointSeed = {
  name?: string
  home?: string | null
  bindings?: Binding[]
  notice?: string
}

const props = defineProps<{model:PointState; tree:Pick<PageTreeState,'notes'|'byId'|'path'>}>()
const emit = defineEmits<{
  active:[value:boolean]; saved:[id:string]; bind:[add:(binding:Binding)=>void]
}>()
const {points,byId,version,busy,submit,pending} = props.model
const modal = ref<HTMLDialogElement>()
const editing = ref(false)
const original = shallowRef<KnowledgePoint>()
const draft = ref<KnowledgePoint>()
const aliases = ref('')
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
const hasSource = computed(()=>draft.value?.bindings.some(b=>b.state==='ok'))
const stale = computed(()=>version.value!==base.value && editing.value)

async function open(point?:KnowledgePoint,merge=false,seed?:PointSeed) {
  if (editing.value || pending.value || busy.value) return
  original.value = point
  draft.value = point ? structuredClone(point) : {
    id:crypto.randomUUID(),name:seed?.name ?? '',aliases:[],question:'',lit:false,
    home:seed?.home ?? null,bindings:seed?.bindings ? structuredClone(seed.bindings) : [],references:[],visits:null,
  }
  for (const link of draft.value.references) link.evidence ??= null
  aliases.value = point?.aliases.join('\n') ?? ''
  initial = JSON.stringify([draft.value,aliases.value])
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
  if (merging.value || JSON.stringify([draft.value,aliases.value])===initial) return close()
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
    if (form.bindings.some(b=>b.note===item.note && b.kind===item.kind && b.state==='ok'
        && b.start===item.start && b.end===item.end)) {
      error.value='已添加同一处原文。'
      return
    }
    error.value = ''
    form.bindings.push(item)
  })
}

function removeSource(item:Binding, index:number) {
  const form = draft.value!
  if (form.references.some(link=>sameSource(item,link.evidence))) {
    error.value='此依据仍是引用出处，请先改选出处或移除对应引用。'
    return
  }
  error.value=''
  form.bindings.splice(index,1)
}

function path(id:string) {
  return props.tree.path(id).map(p=>p.title).join(' / ') || '归属页面已移入回收站'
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
    const {id,name,question,lit} = form
    const bindings = form.bindings.map(({note,anchor,revision,kind,start,end})=>{
      const existing = original.value?.bindings.some(b=>b.note===note && b.anchor===anchor)
      return anchor && !existing ? {note,anchor,revision,kind,start,end} : {note,anchor,revision}
    })
    command = {action:'put',id,home:form.home ?? null,name:name.trim(),question:question.trim(),lit,bindings,
      aliases:aliases.value.split('\n').map(s=>s.trim()).filter(Boolean),
      references:form.references.map(r=>({target:r.target,context:r.context.trim(),
        ...(r.evidence ? {evidence:{...r.evidence}} : {})}))}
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
          <p>将「{{ draft.name }}」并入另一个知识点。保留目标的灰亮状态、原文依据和访问记录。合并后不能直接撤销。</p>
          <label>并入目标
            <select v-model="target" required @change="review">
              <option disabled value="">选择要保留的知识点</option>
              <option v-for="other in others" :key="other.id" :value="other.id">{{ other.name }}</option>
            </select>
          </label>
          <p v-if="loading">核对原文与引用中…</p>
          <div v-if="preview" class="summary">
            <strong>{{ draft.name }} <ArrowRight/> {{ byId.get(target)?.name }}</strong>
            <p>合并后归属：{{ preview.home ? path(preview.home) : '自动跟随原文' }}</p>
            <p>目标{{ byId.get(target)?.lit?'保持点亮':'仍是灰点' }} · 合并后 {{ preview.bindings }} 处依据</p>
            <p>引用 {{ preview.outgoing }} 处 · 被引用 {{ preview.incoming }} 处</p>
            <p v-if="preview.aliases.length">可按这些名称或问题检索：{{ preview.aliases.join('、') }}</p>
            <p v-if="preview.collapsed.length">两点之间的引用将作为内部线索保留，不再连线：{{ preview.collapsed.join('；') }}</p>
          </div>
          <button v-if="error && target && !stale" type="button" @click="review">重新核对</button>
        </template>
        <template v-else>
          <p v-if="notice" class="seed-notice">{{ notice }}</p>
          <label>名称<input ref="nameInput" v-model="draft.name" aria-label="知识点名称" autofocus required maxlength="120" placeholder="例如：HTTPS 身份验证"></label>
          <label>问题或线索<input v-model="draft.question" maxlength="500" placeholder="还有哪一步没想通？"></label>
          <label>学科归属
            <select v-model="draft.home" aria-label="学科归属">
              <option :value="null">自动跟随第一处有效原文，无依据时归入未分类</option>
              <option v-if="draft.home && !tree.byId.value.has(draft.home)" :value="draft.home">{{ path(draft.home) }}</option>
              <option v-for="page in tree.notes.value" :key="page.id" :value="page.id">{{ path(page.id) }}</option>
            </select>
          </label>
          <details :open="!!original">
            <summary>别名</summary>
            <textarea aria-label="别名" v-model="aliases" rows="2" placeholder="每行一个，可留空"></textarea>
          </details>
          <div class="group">
            <strong>原文依据</strong>
            <button type="button" @click="bind"><FilePlus2/>绑定原文</button>
          </div>
          <div class="source" v-for="(item,i) in draft.bindings" :key="item.anchor || item.note">
            <span>{{ item.title }} · {{ item.anchor ? '第 '+(item.start+1)+'–'+item.end+' 行' : '整页' }}
              {{ item.state==='ok' ? '' : '（待核实）' }}</span>
            <button type="button" class="icon" :aria-label="'移除依据：'+item.title" @click="removeSource(item,i)"><X/></button>
          </div>
          <label class="lit"><input type="checkbox" v-model="draft.lit" :disabled="!hasSource && !draft.lit && !original?.lit">我已理解，点亮知识点</label>
          <small v-if="!hasSource">{{ original?.lit ? '原有判断会保留。请修复依据，或手动改为灰点。' : '先记为灰点，绑定已保存的原文后才能点亮。' }}</small>
          <div class="group">
            <strong>引用的知识点</strong>
            <button type="button" :disabled="!others.length" @click="draft.references.push({target:'',context:'',evidence:null})"><Plus/>添加引用</button>
          </div>
          <div v-for="(link,i) in draft.references" :key="i" class="ref-row">
            <span v-if="link.target===draft.id">合并线索（仅可移除）</span>
            <select v-else v-model="link.target" aria-label="引用目标" required>
              <option value="" disabled>选择知识点</option>
              <option v-for="other in others" :key="other.id" :value="other.id">{{ other.name }}</option>
            </select>
            <input v-model="link.context" aria-label="引用说明" :readonly="link.target===draft.id" placeholder="为什么引用它？" required maxlength="500">
            <button class="icon" type="button" aria-label="移除引用" @click="draft.references.splice(i,1)"><X/></button>
            <select v-if="draft.bindings.length" aria-label="引用出处" class="evidence" :disabled="link.target===draft.id" v-model="link.evidence">
              <option :value="null">仅保留引用说明，不指定原文</option>
              <option v-for="item in draft.bindings" :key="item.anchor || item.note" :value="{note:item.note,anchor:item.anchor}"
                :disabled="item.state!=='ok'">{{ bindingLabel(item) }}{{ item.state==='ok'?'':'（已失效）' }}</option>
            </select>
          </div>
        </template>
      </fieldset></div>
      <p v-if="error || stale" role="alert">{{ error }}{{ stale ? ' 知识点已更新，已保留填写内容。请核对后重新打开。' : '' }}</p>
      <div class="row">
        <button type="button" @click="close" :disabled="busy">取消</button>
        <button class="primary" type="submit" :disabled="busy || stale || (merging ? !preview : !draft.name.trim())">
          {{ busy ? '正在保存…' : merging ? '确认合并' : '保存知识点' }}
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
label, strong, summary { font-weight:550; font-size:13px; color:var(--ink) }
label, strong { display:block }
label + label, details { margin-top:12px }
summary { cursor:pointer; color:var(--accent) }
input:not([type=checkbox]),textarea,select { box-sizing:border-box; width:100%; min-width:0; border:1px solid var(--line);
  background:white; border-radius:7px; padding:8px 10px; font:inherit; font-size:14px; font-weight:400; color:var(--ink); outline-color:var(--accent) }
label input:not([type=checkbox]),textarea,label select { margin-top:6px; display:block }
textarea { resize:vertical }
.source,.ref-row,.group,.lit { display:flex; gap:8px; align-items:center }
.source,.group { justify-content:space-between }
.group { margin:14px 0 7px; border-top:1px solid var(--line); padding-top:10px }
.group button { color:var(--accent); background:var(--pale) }
.lit { margin:8px 0; font-weight:400 }
.lit input { margin:0; accent-color:var(--accent) }
.ref-row .evidence { grid-column:1 / 3; color:var(--muted); font-size:13px; background:var(--sidebar); padding-block:5px }
.ref-row + .ref-row { margin-top:14px }
.ref-row { display:grid; grid-template-columns:minmax(95px,1fr) 1.5fr 32px; margin:6px 0 }
small,.source { color:var(--muted); overflow-wrap:anywhere }
.summary { border-radius:9px; padding:12px; background:var(--sidebar); margin:12px 0; overflow-wrap:anywhere }
.summary p { margin:5px 0 0 }
.summary svg { vertical-align:middle }
.seed-notice { margin:0 0 10px; padding:7px 10px; border-radius:7px; background:var(--pale); color:var(--accent); font-size:13px; line-height:1.6 }
[role=alert] { color:#ad4a24; margin-top:10px }
</style>
