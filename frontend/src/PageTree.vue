<script setup lang="ts">
import { computed, nextTick, onDeactivated, onUnmounted, reactive, ref, shallowRef, watch } from 'vue'
import { QMenu } from 'quasar'
import {
  ArrowDown, ArrowUp, ChevronDown, ChevronRight, Ellipsis, FileText,
  FolderInput, FolderOpen, MapPin, Network, Plus, RefreshCw, SquarePen, FileOutput, Trash2,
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
  moveTo: [id: string, parent: string | null, before: string | null]
  reorder: [id: string, direction: -1 | 1]
  island: [id: string, pinned: boolean]
  collect: [id: string]
  organize: [mode:'extract'|'delete', id:string]
}>()

const nav = ref<HTMLElement>()
const menu = ref<string>()
const expanded = reactive(new Set<string>())
const byId = computed(() => new Map(props.notes.map(page => [page.id, page])))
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

type DragState = {
  id: string
  title: string
  startX: number
  startY: number
  x: number
  y: number
  pointerId: number
  active: boolean
}
type DropTarget = {
  kind: 'before' | 'inside' | 'after' | 'root'
  rowId: string | null
  parent: string | null
  before: string | null
  depth: number
}
const drag = ref<DragState>()
const drop = shallowRef<DropTarget>()
let suppressClick = false
let expandTimer: ReturnType<typeof setTimeout> | undefined
let expandCandidate: string | undefined
let scrollFrame = 0

function isSelfOrDescendant(dragId: string, candidate: string | null) {
  let id = candidate
  for (let steps = 0; id && steps <= props.notes.length; steps++) {
    if (id === dragId) return true
    id = byId.value.get(id)?.parent ?? null
  }
  return false
}

function validateTarget(dragId: string, target: DropTarget): DropTarget | undefined {
  const dragged = byId.value.get(dragId)
  if (!dragged) return
  if (target.before === dragId || isSelfOrDescendant(dragId, target.parent)) return
  if (dragged.parent === target.parent) {
    const siblings = children.value.get(target.parent) ?? []
    const index = siblings.findIndex(page => page.id === dragId)
    const nextSibling = siblings[index + 1]?.id ?? null
    if (target.before === nextSibling) return
  }
  return target
}

function resolveDrop(dragId: string, clientX: number, clientY: number): DropTarget | undefined {
  const container = nav.value
  if (!container) return
  const navRect = container.getBoundingClientRect()
  if (clientX < navRect.left - 24 || clientX > navRect.right + 24 ||
      clientY < navRect.top - 16 || clientY > navRect.bottom + 36) return
  const nodes = Array.from(container.querySelectorAll<HTMLElement>('.node[data-id]'))
  if (!nodes.length) return
  const list = rows.value
  let candidate: DropTarget | undefined
  for (let i = 0; i < nodes.length && i < list.length; i++) {
    const rect = nodes[i].getBoundingClientRect()
    const row = list[i]
    if (clientY < rect.top) {
      candidate = { kind:'before', rowId:row.page.id, parent:row.page.parent, before:row.page.id, depth:row.depth }
      break
    }
    if (clientY <= rect.bottom) {
      const ratio = (clientY - rect.top) / Math.max(rect.height, 1)
      if (ratio < 0.25) {
        candidate = { kind:'before', rowId:row.page.id, parent:row.page.parent, before:row.page.id, depth:row.depth }
      } else if (ratio > 0.75) {
        const firstChild = row.branch && expanded.has(row.page.id) ? children.value.get(row.page.id)?.[0] : undefined
        if (firstChild) {
          candidate = { kind:'after', rowId:row.page.id, parent:row.page.id, before:firstChild.id, depth:row.depth + 1 }
        } else {
          const siblings = children.value.get(row.page.parent) ?? []
          const idx = siblings.findIndex(page => page.id === row.page.id)
          const next = siblings[idx + 1]?.id ?? null
          candidate = { kind:'after', rowId:row.page.id, parent:row.page.parent, before:next, depth:row.depth }
        }
      } else {
        candidate = { kind:'inside', rowId:row.page.id, parent:row.page.id, before:null, depth:row.depth + 1 }
      }
      break
    }
  }
  if (!candidate) {
    candidate = { kind:'root', rowId:null, parent:null, before:null, depth:0 }
  }
  return validateTarget(dragId, candidate)
}

function clearExpandTimer() {
  if (expandTimer !== undefined) {
    clearTimeout(expandTimer)
    expandTimer = undefined
  }
  expandCandidate = undefined
}

function scheduleAutoExpand(target: DropTarget | undefined, dragId: string) {
  const rowId = target?.kind === 'inside' ? target.rowId : null
  if (!rowId || rowId === dragId || !children.value.has(rowId) || expanded.has(rowId)) {
    clearExpandTimer()
    return
  }
  if (expandCandidate === rowId) return
  clearExpandTimer()
  expandCandidate = rowId
  expandTimer = setTimeout(() => {
    expandTimer = undefined
    expandCandidate = undefined
    if (drag.value?.active) expanded.add(rowId)
  }, 550)
}

function stopAutoScroll() {
  if (scrollFrame) {
    cancelAnimationFrame(scrollFrame)
    scrollFrame = 0
  }
}

function refreshDrop() {
  const state = drag.value
  if (!state?.active) return
  drop.value = resolveDrop(state.id, state.x, state.y)
  scheduleAutoExpand(drop.value, state.id)
}

function stepAutoScroll() {
  scrollFrame = 0
  const state = drag.value
  const container = nav.value
  if (!state?.active || !container || container.scrollHeight <= container.clientHeight) return
  const rect = container.getBoundingClientRect()
  const edge = 28
  let delta = 0
  if (state.y < rect.top + edge && state.y >= rect.top - 16) delta = -6
  else if (state.y > rect.bottom - edge && state.y <= rect.bottom + 36) delta = 6
  if (!delta) return
  const before = container.scrollTop
  container.scrollTop += delta
  if (container.scrollTop !== before) scrollFrame = requestAnimationFrame(stepAutoScroll)
}

function detachDragListeners() {
  window.removeEventListener('pointermove', onPointerMove)
  window.removeEventListener('pointerup', onPointerUp)
  window.removeEventListener('pointercancel', cancelDrag)
  window.removeEventListener('keydown', onDragKeyDown)
  window.removeEventListener('blur', cancelDrag)
}

function cancelDrag() {
  const wasActive = !!drag.value?.active
  detachDragListeners()
  clearExpandTimer()
  stopAutoScroll()
  drag.value = undefined
  drop.value = undefined
  if (wasActive) {
    suppressClick = true
    setTimeout(() => { suppressClick = false }, 0)
  }
}

function onDragKeyDown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.preventDefault()
    cancelDrag()
  }
}

function onPointerMove(event: PointerEvent) {
  const state = drag.value
  if (!state || event.pointerId !== state.pointerId) return
  state.x = event.clientX
  state.y = event.clientY
  if (!state.active) {
    if (Math.hypot(event.clientX - state.startX, event.clientY - state.startY) < 5) return
    state.active = true
    menu.value = undefined
    window.getSelection()?.removeAllRanges()
  }
  event.preventDefault()
  refreshDrop()
  if (!scrollFrame) scrollFrame = requestAnimationFrame(stepAutoScroll)
}

function onPointerUp(event: PointerEvent) {
  const state = drag.value
  if (!state || event.pointerId !== state.pointerId) return
  // A wheel or auto-scroll can move the rows before the next scroll event.
  const target = state.active ? resolveDrop(state.id, event.clientX, event.clientY) : undefined
  cancelDrag()
  if (!target) return
  if (target.parent) expanded.add(target.parent)
  emit('moveTo', state.id, target.parent, target.before)
}

function onPointerDown(event: PointerEvent, page: Page) {
  if (props.busy || event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
  if (drag.value) cancelDrag()
  drag.value = {
    id: page.id,
    title: page.title,
    startX: event.clientX,
    startY: event.clientY,
    x: event.clientX,
    y: event.clientY,
    pointerId: event.pointerId,
    active: false,
  }
  window.addEventListener('pointermove', onPointerMove, { passive: false })
  window.addEventListener('pointerup', onPointerUp)
  window.addEventListener('pointercancel', cancelDrag)
  window.addEventListener('keydown', onDragKeyDown)
  window.addEventListener('blur', cancelDrag)
}

function onSelect(id: string) {
  if (suppressClick) return
  emit('select', id)
}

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
watch([() => props.busy, () => props.notes], () => {
  if (drag.value) cancelDrag()
})
onDeactivated(() => { menu.value = undefined; cancelDrag() })
onUnmounted(cancelDrag)
</script>

<template>
  <div class="side-label tree-heading">
    <FolderOpen/>我的笔记
    <button aria-label="刷新页面树" title="刷新页面树" :disabled="busy" @click="emit('refresh')"><RefreshCw/></button>
    <button aria-label="新建根页面" title="新建根页面" :disabled="busy" @click="emit('create', null)"><Plus/></button>
  </div>
  <nav ref="nav" aria-label="笔记" :aria-busy="busy" :class="{ dragging: drag?.active }" @scroll="refreshDrop">
    <div v-for="{ page, depth, branch, first, last } in rows" :key="page.id"
      :data-id="page.id"
      class="node" :class="{
        current: active === page.id,
        opened: menu === page.id,
        'dragging-source': drag?.active && drag.id === page.id,
        'drop-before': drop?.rowId === page.id && drop.kind === 'before',
        'drop-inside': drop?.rowId === page.id && drop.kind === 'inside',
        'drop-after': drop?.rowId === page.id && drop.kind === 'after',
      }"
      :style="{
        marginLeft: depth * 14 + 'px',
        '--drop-indent': drop?.rowId === page.id && drop.kind === 'after' && drop.depth > depth ? '14px' : '0px',
      }">
      <button v-if="branch" class="compact" :aria-expanded="expanded.has(page.id)"
        :aria-label="(expanded.has(page.id) ? '折叠：' : '展开：') + page.title" @click="toggle(page.id)">
        <component :is="expanded.has(page.id) ? ChevronDown : ChevronRight"/>
      </button>
      <button class="page-link" :class="{ active:active === page.id }" :aria-label="page.title"
        :aria-current="active === page.id ? 'page' : undefined" :title="page.title"
        @pointerdown="onPointerDown($event, page)" @click="onSelect(page.id)">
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
                <template v-if="depth <= 1">
                  <button :aria-describedby="page.island ? 'unpin-hint' : undefined" @click="emit('island', page.id, !page.island)">
                    <MapPin/>{{ page.island ? '取消固定' : '固定为云图' }}{{ depth === 0 ? '母岛' : '子岛' }}
                  </button>
                  <small v-if="page.island" id="unpin-hint">
                    <template v-if="depth === 0 && children.get(page.id)?.some(child => child.island)">同时取消直属子岛的固定。<br></template>
                    不会删除知识点或正文。
                  </small>
                </template>
                <button @click="emit('collect', page.id)"><Network/>收为知识点</button>
                <button @click="emit('organize','extract',page.id)"><FileOutput/>提取章节</button>
                <button class="remove" @click="emit('organize','delete',page.id)"><Trash2/>删除页面</button>
              </template>
            </div>
          </QMenu>
        </button>
      </div>
    </div>
    <div v-if="drag?.active" class="root-drop" :class="{ active: drop?.kind === 'root' }">移至根层末尾</div>
  </nav>
  <Teleport to="body">
    <div v-if="drag?.active" class="drag-ghost" :style="{ left: drag.x + 'px', top: drag.y + 'px' }">
      <FileText/><span>{{ drag.title }}</span>
    </div>
  </Teleport>
</template>

<style scoped>
.tree-heading { padding-right:3px; gap:7px }
.tree-heading button, .compact { padding:0; flex:none; width:23px; height:25px; color:var(--muted) }
.tree-heading button:first-of-type { margin-left:auto }
.tree-heading button + button { margin-left:-4px }
.tree-heading button:first-of-type svg { width:14px }
.compact svg { width:15px }
nav { flex:none; overflow:auto; max-height:clamp(36px, 43dvh, 100% - 275px); margin:5px 0 18px }
nav.dragging { user-select:none; cursor:grabbing }
nav.dragging .node-tools { opacity:0 !important; pointer-events:none !important }
.node {
  position:relative; display:flex; align-items:center; color:#485369; border-radius:7px; min-width:132px;
  padding:0 3px; height:36px;
}
.node + .node { margin-top:2px }
.node:hover, .node.opened { background:#edf0f6 }
.node.current { background:var(--pale); color:#275cc6; font-weight:600 }
.node.dragging-source { opacity:0.42 }
.node.drop-inside { background:var(--pale); box-shadow:inset 0 0 0 1.5px var(--accent) }
.node.drop-before::before, .node.drop-after::after {
  content:''; position:absolute; left:var(--drop-indent, 0px); right:4px; height:2px;
  background:var(--accent); border-radius:2px; pointer-events:none; z-index:2;
}
.node.drop-before::before { top:-2px }
.node.drop-after::after { bottom:-2px }
.root-drop {
  margin-top:6px; padding:6px 8px; border-radius:7px; border:1px dashed var(--line);
  font-size:12px; color:var(--muted); text-align:center;
}
.root-drop.active { border-color:var(--accent); background:var(--pale); color:var(--accent) }
.drag-ghost {
  position:fixed; transform:translate(14px, 12px); pointer-events:none; z-index:9999;
  display:inline-flex; align-items:center; gap:7px; max-width:220px; padding:6px 10px;
  border-radius:8px; background:rgba(255,255,255,0.96); border:1px solid var(--accent);
  box-shadow:0 6px 18px rgba(30,45,65,0.16); font-size:13px; color:var(--ink);
}
.drag-ghost svg { width:14px; height:14px; flex:none; color:var(--accent) }
.drag-ghost span { overflow:hidden; text-overflow:ellipsis; white-space:nowrap }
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
.page-menu small { padding:0 10px 5px; line-height:1.5; color:var(--muted) }
.page-menu button:nth-child(3) { margin-top:5px }
.page-menu .remove { color:#b03636; margin-top:4px }
.page-menu .remove svg { color:inherit }
</style>
