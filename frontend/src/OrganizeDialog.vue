<script setup lang="ts">
import { computed, onDeactivated, onUnmounted, ref, shallowRef } from 'vue'
import { ArrowLeft, RotateCcw, X } from '@lucide/vue'
import { account, authorized } from './access'
import { desktopCall, desktopLibrary } from './desktop/api'
import type { Backlink } from './session'
import type { Change, PageTreeState } from './tree'

type Intent = { mode:'delete'|'extract'; id:string } | { mode:'trash' }
type Preview = {
  id:string; title:string; revision:number; treeVersion:number; token:string; backlinks:Backlink[]
}
type Deletion = Preview & { children:{ id:string; title:string }[] }
type Section = { start:number; end:number; label:string }
type Source = { id:string; revision:number; text:string; choices:(Section & {kind:string})[] }
type Extraction = Preview & Section & { blocked:string|null }
type Removed = { id:string; title:string; parent:string|null; deletedAt:string; revision:number }
type Trash = { treeVersion:number; notes:Removed[] }

type OrganizeTree = Pick<PageTreeState,'notes'|'byId'|'version'|'busy'|'refresh'|'path'> & {
  submit(change:Change,base:number):Promise<{id:string}|undefined>
}
const props = defineProps<{tree:OrganizeTree; unsafe:ReadonlySet<string>}>()
const emit = defineEmits<{active:[value:boolean]; completed:[change:Change,id:string]}>()
const { notes, byId, version, busy, submit } = props.tree
const modal = ref<HTMLDialogElement>()
const intent = shallowRef<Intent>()
const deletion = shallowRef<Deletion>()
const trash = shallowRef<Trash>()
const restoring = shallowRef<Removed>()
const source = shallowRef<Source>()
const start = ref<number>()
const extraction = shallowRef<Extraction>()
const parent = ref<string|null>()
const title = ref('')
const loading = ref(false)
const error = ref('')
let request:AbortController|undefined

const heading = computed(()=>restoring.value ? '恢复页面' : intent.value &&
  ({delete:'删除页面',trash:'回收站',extract:'提取章节'}[intent.value.mode]))
const unsafe = computed(()=>intent.value && intent.value.mode!=='trash' && props.unsafe.has(intent.value.id))
const preview = computed(()=>deletion.value || extraction.value)
const base = computed(()=>preview.value?.treeVersion ?? trash.value?.treeVersion)
const stale = computed(()=>base.value!==undefined && base.value!==version.value)
const sections = computed(()=>source.value?.choices.filter(c=>c.kind==='section') ?? [])
const excerpt = computed(()=>{
  const selected = extraction.value
  return selected && source.value?.text.split('\n').slice(selected.start,selected.end).join('\n')
})
const destinations = computed(()=>{
  const id = deletion.value?.id
  return id ? notes.value.filter(n=>!props.tree.path(n.id).some(p=>p.id===id)) : notes.value
})
const fullTitle = (id:string) => props.tree.path(id).map(n=>n.title).join(' / ')

function dismiss() {
  request?.abort()
  modal.value?.close()
  intent.value = deletion.value = extraction.value = source.value = trash.value = restoring.value = undefined
  emit('active',false)
}
onDeactivated(dismiss)
onUnmounted(()=>request?.abort())

async function read<T>(op:'trash'|'targets'|'deletion'|'extraction',signal:AbortSignal,id?:string,start?:number):Promise<T> {
  const library=desktopLibrary.value
  if (library) {
    const data=await desktopCall<T>(library,'organize.'+op,{id,start})
    signal.throwIfAborted()
    return data
  }
  const path=op==='trash' ? '/api/trash'
    : '/api/notes/'+encodeURIComponent(id!)+'/'+op+(start===undefined?'':'?start='+start)
  const response = await authorized(path,{signal:AbortSignal.any([signal,AbortSignal.timeout(15000)])})
  const data = await response.json()
  signal.throwIfAborted()
  if (!response.ok) throw new Error(data.error || '无法读取页面信息。')
  if (data.library!==account.value?.library) throw new Error('工作区已切换。')
  return data
}

// Changing the section invalidates both the displayed excerpt and its confirmation.
async function load(recheck=false) {
  const task = intent.value
  if (!task || unsafe.value) return
  request?.abort()
  const {signal} = request = new AbortController()
  error.value = ''
  loading.value = true
  extraction.value = undefined
  try {
    if (recheck) {
      await props.tree.refresh()
      signal.throwIfAborted()
    }
    if (task.mode==='trash') {
      restoring.value = undefined
      trash.value = await read<Trash>('trash',signal)
      return
    }
    if (task.mode==='delete') {
      const info = await read<Deletion>('deletion',signal,task.id)
      if (info.id!==task.id) throw new Error('页面已变化。')
      deletion.value = info
      parent.value = info.children.length ? undefined : null
      return
    }
    if (!source.value || recheck) {
      const document = await read<Source>('targets',signal,task.id)
      if (document.id!==task.id) throw new Error('页面已变化。')
      source.value = document
      start.value = sections.value.find(s=>s.start===start.value)?.start ?? sections.value[0]?.start
    }
    const selected = sections.value.find(s=>s.start===start.value)
    if (!selected) return
    const info = await read<Extraction>('extraction',signal,task.id,selected.start)
    if (info.id!==task.id || info.revision!==source.value.revision ||
        info.start!==selected.start || info.end!==selected.end) throw new Error('正文或章节范围已变化。')
    extraction.value = info
    title.value = info.label
  } catch (e) {
    if (!signal.aborted) error.value = e instanceof Error && e.name==='Error' ? e.message :
      desktopLibrary.value ? '无法核对，请检查知识库。' : '无法核对，请检查网络。'
  } finally {
    if (!signal.aborted) loading.value = false
  }
}

function open(task:Intent) {
  if (modal.value?.open || !(account.value || desktopLibrary.value)) return
  intent.value = task
  start.value = undefined
  loading.value = false
  error.value = ''
  modal.value!.showModal()
  emit('active',true)
  void load()
}
defineExpose({open})

function restore(page:Removed) {
  restoring.value = page
  title.value = page.title
  parent.value = page.parent && byId.value.has(page.parent) ? page.parent : null
}

const command = computed<Change|undefined>(()=>{
  if (unsafe.value || loading.value || busy.value || error.value || stale.value) return
  if (deletion.value && parent.value!==undefined) {
    const {id,revision,token} = deletion.value
    return {action:'delete',id,revision,token,parent:parent.value}
  }
  const name = title.value.trim()
  if (!name) return
  if (restoring.value && parent.value!==undefined) {
    return {action:'restore',id:restoring.value.id,parent:parent.value,title:name}
  }
  if (extraction.value && !extraction.value.blocked) {
    const {id,revision,start,token} = extraction.value
    return {action:'extract',id,revision,start,title:name,token}
  }
})

async function confirm() {
  const change = command.value
  const task = intent.value
  if (!change || base.value===undefined) return
  try {
    const result = await submit(change,base.value)
    if (task!==intent.value || !(account.value || desktopLibrary.value)) return
    dismiss()
    if (result) emit('completed',change,result.id)
  } catch (e) {
    if (task===intent.value) error.value = e instanceof Error ? e.message : '操作失败，请重新核对。'
  }
}
</script>

<template>
  <dialog ref="modal" :aria-label="heading" @cancel.prevent="!busy && dismiss()" @click.self="!busy && dismiss()">
    <section v-if="intent" class="card">
      <button type="button" class="icon close" aria-label="关闭" :disabled="busy" @click="dismiss"><X/></button>
      <h2>{{ heading }}</h2>
      <div class="body">
        <p v-if="unsafe" role="alert">当前页面有未保存的内容或待核操作，请先处理后再整理。</p>
        <template v-else>
          <template v-if="trash && !restoring">
            <p v-if="!trash.notes.length">回收站为空。</p>
            <div v-for="item in trash.notes" :key="item.id" class="removed">
              <div><strong>{{ item.title }}</strong><small>{{ item.deletedAt }}</small></div>
              <button :aria-label="'恢复：'+item.title" :disabled="!!error || stale || loading" @click="restore(item)">
                <RotateCcw/>恢复
              </button>
            </div>
          </template>
          <template v-if="deletion">
            <p>将「{{ deletion.title }}」（修订 {{ deletion.revision }}）移入回收站。保留正文和附件，引用此页的入口将失效。</p>
            <template v-if="deletion.children.length">
              <strong>需安置的直属子页 · {{ deletion.children.length }}</strong>
              <ul class="children"><li v-for="child in deletion.children" :key="child.id">{{ child.title }}</li></ul>
            </template>
          </template>
          <template v-if="restoring">
            <p>恢复「{{ restoring.title }}」的正文和原有身份。已安置的子页不会自动移回。</p>
            <label>页面标题<input v-model="title" :disabled="busy" autocomplete="off"></label>
          </template>
          <label v-if="restoring || deletion?.children.length">
            {{ restoring ? '恢复到' : '子页移至' }}
            <select v-model="parent" :aria-label="restoring ? '恢复到' : '子页移至'" :disabled="busy">
              <option v-if="deletion" :value="undefined" disabled>请选择安置位置</option>
              <option :value="null">我的笔记（根层）</option>
              <option v-for="page in destinations" :key="page.id" :value="page.id">{{ fullTitle(page.id) }}</option>
            </select>
          </label>
          <template v-if="source">
            <p v-if="!sections.length">此页没有可提取的 Markdown 标题章节。</p>
            <label v-else>选择章节
              <select v-model="start" aria-label="选择章节" :disabled="busy" @change="load()">
                <option v-for="s in sections" :key="s.start" :value="s.start">第 {{ s.start+1 }} 行 · {{ s.label }}</option>
              </select>
            </label>
            <template v-if="extraction">
              <small>「{{ extraction.title }}」第 {{ extraction.start+1 }}–{{ extraction.end }} 行 · 修订 {{ extraction.revision }}</small>
              <pre>{{ excerpt }}</pre>
              <p v-if="extraction.blocked" class="problem" role="alert">{{ extraction.blocked }}</p>
              <template v-else>
                <label>子页标题<input v-model="title" :disabled="busy" autocomplete="off"></label>
                <p>章节将保存为子页，原位置替换为链接。嵌入原页面的内容也会更新。</p>
              </template>
            </template>
          </template>
          <template v-if="preview">
            <strong>已保存的反链与知识点依据 · {{ preview.backlinks.length }}</strong>
            <ul v-if="preview.backlinks.length" class="impacts">
              <li v-for="(link,i) in preview.backlinks" :key="i">
                <span>{{ link.title }}</span>
                <small v-if="link.home">学科归属 · 暂移到未分类</small>
                <small v-else-if="link.point">知识点 · {{ link.anchor ? '第 '+(link.line+1)+' 行' : '整页' }}<template v-if="link.evidenceCount"> · {{ link.evidenceCount }} 处引用</template></small>
                <small v-else>{{ link.embed?'嵌入':'链接' }} · 第 {{ link.line+1 }} 行</small>
              </li>
            </ul>
          </template>
          <p v-if="loading" role="status">正在核对…</p>
          <p v-else-if="error || stale" class="problem" role="alert">{{ error || '页面树已变化，请重新核对。' }}</p>
        </template>
      </div>
      <div class="row">
        <button v-if="restoring" :disabled="busy" @click="restoring=undefined"><ArrowLeft/>回收站</button>
        <button :disabled="busy" @click="dismiss">取消</button>
        <button v-if="!unsafe && (error || stale)" class="primary" :disabled="busy || loading" @click="load(true)">重新核对</button>
        <button v-else-if="!unsafe && (preview || restoring)" :class="deletion ? 'danger' : 'primary'" :disabled="!command" @click="confirm">
          {{ busy ? '正在处理…' : deletion ? '移入回收站' : restoring ? '确认恢复' : '确认提取' }}
        </button>
      </div>
    </section>
  </dialog>
</template>

<style scoped>
dialog { width:min(540px,94vw); background:white }
.card { display:flex; flex-direction:column; max-width:none; max-height:85dvh }
.body { overflow:auto; overflow-wrap:anywhere; min-height:0; padding:2px }
strong { font-weight:550 }
small { display:block; font-size:12px; color:var(--muted); line-height:1.6 }
label { display:block; margin-bottom:14px }
input,select { width:100%; min-width:0; background:white; font:inherit; color:inherit;
  margin-top:7px; padding:9px; border:1px solid #ccd5e5; border-radius:7px; outline-color:var(--accent) }
.card pre { margin:6px 0 14px; max-height:20vh }
ul { margin:8px 0 14px; padding:8px 12px; background:var(--sidebar); border-radius:8px }
.children { display:flex; flex-wrap:wrap; gap:5px 15px; list-style:none }
.impacts li,.removed { display:flex; align-items:center; justify-content:space-between; gap:10px; padding:5px 0 }
.impacts small,.removed button { flex:none }
.removed + .removed { border-top:1px solid var(--line) }
.removed button { color:var(--accent) }
.removed small { margin-top:3px }
.row button:first-child:has(svg) { margin-right:auto }
.row button.danger:hover:not(:disabled) { background:#ffe0df; color:#992d2d }
p.problem { margin:13px 0 0; color:#ac3838 }
</style>
