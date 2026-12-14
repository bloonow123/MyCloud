<script setup lang="ts">
import { computed, nextTick, onDeactivated, reactive, ref, watch } from 'vue'
import { QMenu } from 'quasar'
import {
  ArrowDown, ArrowUp, ChevronDown, ChevronRight, Ellipsis, FileText,
  FolderInput, FolderOpen, Plus, RefreshCw, SquarePen, FileOutput, Trash2,
} from '@lucide/vue'

import type { Page } from './tree'
const props = withDefaults(defineProps<{
  notes: readonly Page[]
  active?: string
  dirty: ReadonlySet<string>
  busy: boolean
  allowOrganize?: boolean
}>(), { allowOrganize:true })
const emit = defineEmits<{
  select: [id: string]
  refresh: []
  create: [parent: string | null]
  rename: [id: string]
  move: [id: string]
  reorder: [id: string, direction: -1 | 1]
  organize: [mode:'extract'|'delete', id:string]
}>()

const nav = ref<HTMLElement>()
const menu = ref<string>()
const expanded = reactive(new Set<string>())
const children = computed(() => {
  const groups = new Map<string | null, Page[]>()
  for (const page of props.notes) {
    const siblings = groups.get(page.parent)
    if (siblings) siblings.push(page)
    else groups.set(page.parent, [page])
  }
  return groups
})
const rows = computed(() => {
  const visible: { page: Page; depth: number; branch: boolean; first: boolean; last: boolean }[] = []
  function append(parent: string | null, depth: number) {
    const items = children.value.get(parent)
    items?.forEach((page, index) => {
      const branch = children.value.has(page.id)
      visible.push({ page, depth, branch, first:index === 0, last:index === items.length - 1 })
      if (branch && expanded.has(page.id)) append(page.id, depth + 1)
    })
  }
  append(null, 0)
  return visible
})

function toggle(id: string) {
  menu.value = undefined
  if (!expanded.delete(id)) expanded.add(id)
}

// Only navigation or a new tree snapshot reveals the current path. Collapsing
// a branch never changes the editor or immediately reopens that branch.
watch([() => props.active, () => props.notes], async ([active, notes]) => {
  menu.value = undefined
  if (!active) return
  const parents = new Map(notes.map(page => [page.id, page.parent]))
  let id = parents.get(active)
  for (let depth = 0; id && depth < notes.length; depth++) {
    expanded.add(id)
    id = parents.get(id)
  }
  await nextTick()
  nav.value?.querySelector('.page-link.active')?.scrollIntoView({ block:'nearest', inline:'nearest' })
}, { immediate:true })
onDeactivated(() => { menu.value = undefined })
</script>

<template>
  <div class="side-label tree-heading">
    <FolderOpen/>我的笔记
    <button aria-label="刷新页面树" title="刷新页面树" :disabled="busy" @click="emit('refresh')"><RefreshCw/></button>
    <button aria-label="新建根页面" title="新建根页面" :disabled="busy" @click="emit('create', null)"><Plus/></button>
  </div>
  <nav ref="nav" aria-label="笔记" :aria-busy="busy">
    <div v-for="{ page, depth, branch, first, last } in rows" :key="page.id"
      class="node" :class="{ current:active === page.id, opened:menu === page.id }"
      :style="{ marginLeft:depth * 14 + 'px' }">
      <button v-if="branch" class="compact" :aria-expanded="expanded.has(page.id)"
        :aria-label="(expanded.has(page.id) ? '折叠：' : '展开：') + page.title" @click="toggle(page.id)">
        <component :is="expanded.has(page.id) ? ChevronDown : ChevronRight"/>
      </button>
      <button class="page-link" :class="{ active:active === page.id }" :aria-label="page.title"
        :aria-current="active === page.id ? 'page' : undefined" :title="page.title" @click="emit('select', page.id)">
        <FileText v-if="!branch"/><span>{{ page.title }}</span>
        <i v-if="dirty.has(page.id)" title="未保存"></i>
      </button>
      <div class="node-tools">
        <button class="compact" :aria-label="'新建子页面：' + page.title" title="新建子页面"
          :disabled="busy" @click="emit('create', page.id)"><Plus/></button>
        <button class="compact" :aria-label="'更多操作：' + page.title" title="更多操作" :disabled="busy"
          :aria-expanded="menu === page.id" @click="menu = menu === page.id ? undefined : page.id">
          <Ellipsis/>
          <QMenu v-if="menu === page.id" :model-value="true" no-parent-event auto-close
            anchor="bottom end" self="top end" :offset="[0,4]" @before-hide="menu = undefined">
            <div class="page-menu">
              <button @click="emit('rename', page.id)"><SquarePen/>重命名</button>
              <button @click="emit('move', page.id)"><FolderInput/>移动到…</button>
              <button :disabled="first" @click="emit('reorder', page.id, -1)"><ArrowUp/>上移</button>
              <button :disabled="last" @click="emit('reorder', page.id, 1)"><ArrowDown/>下移</button>
              <template v-if="allowOrganize">
                <button @click="emit('organize','extract',page.id)"><FileOutput/>提取章节</button>
                <button class="remove" @click="emit('organize','delete',page.id)"><Trash2/>删除页面</button>
              </template>
            </div>
          </QMenu>
        </button>
      </div>
    </div>
  </nav>
</template>

<style scoped>
.tree-heading { padding-right:3px; gap:7px }
.tree-heading button, .compact { padding:0; flex:none; width:23px; height:25px; color:var(--muted) }
.tree-heading button:first-of-type { margin-left:auto }
.tree-heading button + button { margin-left:-4px }
.tree-heading button:first-of-type svg { width:14px }
.compact svg { width:15px }
nav { flex:none; overflow:auto; max-height:clamp(36px, 43dvh, 100% - 275px); margin:5px 0 18px }
.node {
  display:flex; align-items:center; color:#485369; border-radius:7px; min-width:132px;
  padding:0 3px; height:36px;
}
.node + .node { margin-top:2px }
.node:hover, .node.opened { background:#edf0f6 }
.node.current { background:var(--pale); color:#275cc6; font-weight:600 }
.node .compact:hover:not(:disabled), .node.opened .compact:last-child { background:#dce4f2; color:var(--ink) }
.page-link { flex:1; min-width:0; justify-content:flex-start; padding:0 5px; gap:9px; height:100% }
.page-link:hover:not(:disabled) { background:none; color:inherit }
.page-link:focus-visible { outline-offset:-2px }
.page-link span { overflow:hidden; text-overflow:ellipsis }
.page-link i { flex:none; margin-left:auto }
.node-tools { display:flex; justify-content:flex-end; width:0; flex:none; opacity:0; pointer-events:none }
.node:is(:hover,:focus-within,.opened) .node-tools { width:auto; opacity:1; pointer-events:auto }
@media (hover:none) {
  .node-tools { width:auto; opacity:1; pointer-events:auto }
}
.page-menu { display:grid; padding:5px; min-width:140px; color:#39475e }
.page-menu button { justify-content:flex-start; font-size:13px; gap:10px }
.page-menu svg { width:15px; color:var(--muted) }
.page-menu button:nth-child(3) { margin-top:5px }
.page-menu .remove { color:#b03636; margin-top:4px }
.page-menu .remove svg { color:inherit }
</style>
