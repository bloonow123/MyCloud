<script setup lang="ts">
import { computed, nextTick, onDeactivated, ref, shallowRef } from 'vue'
import { FileText, Search, X } from '@lucide/vue'
import type { Change, PageTreeState } from './tree'

type Form = { kind:'create'; parent:string|null; link?:boolean }
  | { kind:'rename'|'move'; id:string }
  | { kind:'open'|'link' }
const props = defineProps<{tree:PageTreeState}>()
const emit = defineEmits<{ selected:[id:string]; linked:[id:string]; created:[id:string,link:boolean] }>()
const { notes, byId, path, submit, busy } = props.tree
const modal = ref<HTMLDialogElement>()
const form = shallowRef<Form>({kind:'open'})
const title = ref('')
const parent = ref<string|null>(null)
const error = ref('')
let base = 0
const picking = computed(() => form.value.kind === 'open' || form.value.kind === 'link')
const heading = computed(() => {
  const f = form.value
  if (f.kind === 'create') return f.parent ? '新建子页面' : '新建根页面'
  return {rename:'重命名',move:'移动页面',open:'快速打开',link:'插入页面链接'}[f.kind]
})
const fullTitle = (id:string) => path(id).map(p=>p.title).join(' / ')
const choices = computed(() => {
  const f = form.value
  if (f.kind === 'move') return notes.value.filter(n=>!path(n.id).some(a=>a.id===f.id))
  if (!picking.value) return []
  const needle = title.value.trim().toLowerCase()
  return notes.value.filter(n=>n.title.toLowerCase().includes(needle)).slice(0,50)
})

async function open(value:Form) {
  base = props.tree.version.value
  form.value = value
  error.value = ''
  parent.value = value.kind === 'move' ? byId.value.get(value.id)!.parent : null
  title.value = value.kind === 'rename' ? byId.value.get(value.id)!.title : ''
  await nextTick()
  modal.value!.showModal()
  modal.value!.querySelector('input')?.select()
}
defineExpose({ open })
onDeactivated(()=>modal.value?.close())

function pick(id:string) {
  modal.value?.close()
  if (form.value.kind === 'link') emit('linked',id)
  else emit('selected',id)
}

async function confirm() {
  if (busy.value) return
  const f = form.value
  const text = title.value.trim()
  let change: Change
  switch (f.kind) {
    case 'create': change = {action:'create',parent:f.parent,title:text}; break
    case 'rename': change = {action:'rename',id:f.id,title:text}; break
    case 'move': change = {action:'move',id:f.id,parent:parent.value,before:null}; break
    default:
      if (choices.value.length) pick(choices.value[0].id)
      return
  }
  error.value = ''
  try {
    const receipt = await submit(change,base)
    modal.value?.close()
    if (receipt && f.kind === 'create') emit('created',receipt.id,!!f.link)
  } catch (e) {
    error.value = e instanceof Error ? e.message : '操作未完成，请重新核对。'
  }
}
</script>

<template>
  <dialog ref="modal" :aria-label="heading" @cancel="busy && $event.preventDefault()"
    @click.self="!busy && modal?.close()">
    <form class="card" @submit.prevent="confirm">
      <button type="button" aria-label="关闭" class="icon close" :disabled="busy" @click="modal?.close()"><X/></button>
      <h2>{{ heading }}</h2>
      <template v-if="picking">
        <label class="find"><Search/><input aria-label="按标题查找" placeholder="输入页面标题…" v-model="title" autofocus></label>
        <div class="options">
          <button v-for="page in choices" type="button" :key="page.id" @click="pick(page.id)">
            <FileText/><span>{{ page.title }}<small>{{ page.parent ? fullTitle(page.parent) : '我的笔记' }}</small></span>
          </button>
          <p v-if="!choices.length">没有匹配的页面</p>
        </div>
      </template>
      <template v-else>
        <template v-if="form.kind==='move'">
          <p>{{ fullTitle(form.id) }}</p>
          <label>移动到
            <select v-model="parent" :disabled="busy" autofocus>
              <option :value="null">我的笔记（根层）</option>
              <option v-for="n in choices" :key="n.id" :value="n.id">{{ fullTitle(n.id) }}</option>
            </select>
          </label>
        </template>
        <template v-else>
          <p v-if="form.kind==='create' && form.parent">{{ fullTitle(form.parent) }}</p>
          <label>页面标题
            <input v-model="title" autofocus autocomplete="off" placeholder="输入标题" required :disabled="busy">
          </label>
          <small v-if="form.kind==='create' && form.link">创建后在当前草稿中插入链接，不会保存父页正文。</small>
        </template>
        <p v-if="error" class="problem" role="alert">{{ error }}</p>
        <div class="row">
          <button type="button" :disabled="busy" @click="modal?.close()">取消</button>
          <button class="primary" type="submit" :disabled="busy || (form.kind==='move' ? byId.get(form.id)?.parent===parent : !title.trim())">
            {{ form.kind==='create'?'创建':form.kind==='move'?'移动':'确认重命名' }}
          </button>
        </div>
      </template>
    </form>
  </dialog>
</template>

<style scoped>
input, select { width:100%; font:inherit; margin-top:8px; color:var(--ink); background:white;
  border:1px solid #ccd5e5; outline-color:var(--accent); padding:10px 12px; border-radius:7px }
small { display:block; margin-top:7px; color:var(--muted); line-height:1.6 }
p { overflow-wrap:anywhere }
p.problem { margin-top:14px; color:#ac3838 }
.find { position:relative; display:block }
.find svg { width:17px; position:absolute; left:12px; top:10px; color:var(--muted) }
.find input { margin:0; padding-left:38px }
.options { margin-top:14px; max-height:44vh; overflow:auto }
.options button { display:flex; height:auto; width:100%; justify-content:flex-start; text-align:left; gap:12px; padding:9px 12px }
.options button:first-child { background:var(--pale); color:var(--accent) }
.options span, .options small { overflow:hidden; text-overflow:ellipsis }
.options small { margin-top:2px }
</style>
