<script setup lang="ts">
import {computed, reactive, ref, nextTick, watch} from 'vue'
import {QMenu} from 'quasar'
import {ChevronRight, ChevronDown, Folder, FolderOpen, Ellipsis, FilePlus2, FolderPlus, FileText} from '@lucide/vue'
import {parent,title,type Entry} from './api'

export type FileAction='file'|'folder'|'rename'|'move'|'copy'|'recycle'|'search'
const props=defineProps<{entries:Entry[]; active?:string; dirty:Set<string>; name:string}>()
const emit=defineEmits<{open:[path:string]; action:[kind:FileAction,path:string]}>()
const expanded=reactive(new Set<string>())
const focus=ref('')
const nav=ref<HTMLElement>()
const children=computed(()=>{
  const result=new Map<string,Entry[]>()
  for(const entry of props.entries){
    const dir=parent(entry.path)
    const items=result.get(dir)
    if(items)items.push(entry)
    else result.set(dir,[entry])
  }
  return result
})
const visible=computed(()=>{
  const rows:{entry:Entry;level:number}[]=[]
  function add(dir:string,level:number){
    for(const entry of children.value.get(dir)??[]){
      rows.push({entry,level})
      if(entry.dir&&expanded.has(entry.path))add(entry.path,level+1)
    }
  }
  add('',0)
  return rows
})
function toggle(path:string){
  if(expanded.has(path))expanded.delete(path)
  else expanded.add(path)
}
function reveal(path:string,dir=false){
  for(let folder=dir?path:parent(path);folder;folder=parent(folder))expanded.add(folder)
  focus.value=path
  void nextTick(()=>nav.value?.querySelector('.current')?.scrollIntoView({block:'nearest'}))
}
watch(()=>props.active,path=>{if(path)reveal(path)},{immediate:true})
function click(item:Entry){
  focus.value=item.path
  if(item.dir)toggle(item.path)
  else emit('open',item.path)
}
defineExpose({reveal})
</script>

<template>
  <div class="tree-heading">
    <strong :title="name">{{name}}</strong>
    <button class="icon" title="新建文章 (Ctrl+N)" aria-label="新建文章" @click="emit('action','file','')"><FilePlus2/></button>
    <button class="icon" title="新建目录" aria-label="新建目录" @click="emit('action','folder','')"><FolderPlus/></button>
  </div>
  <nav ref="nav" aria-label="目录与文章">
    <div v-if="!entries.length" class="empty-dir">还没有文章或目录</div>
    <div v-for="{entry:e,level} in visible" :key="e.path" class="node" :class="{current:(focus||active)===e.path}"
      :style="{paddingLeft:5+level*13+'px'}">
      <button class="page-link" :aria-expanded="e.dir?expanded.has(e.path):undefined" :title="e.path" @click="click(e)">
        <template v-if="e.dir">
          <component :is="expanded.has(e.path)?ChevronDown:ChevronRight"/>
          <component :is="expanded.has(e.path)?FolderOpen:Folder"/>
        </template>
        <FileText v-else class="file"/>
        <span>{{e.dir?e.path.split('/').at(-1):title(e.path)}}</span>
        <i v-if="dirty.has(e.path)" title="未保存"/>
      </button>
      <button class="icon options" :aria-label="'管理：'+e.path"><Ellipsis/>
        <QMenu auto-close anchor="bottom right" self="top right">
          <div class="file-actions">
            <template v-if="e.dir">
              <button @click="emit('action','file',e.path)">新建文章</button>
              <button @click="emit('action','folder',e.path)">新建目录</button>
              <button @click="emit('action','search',e.path)">在此目录中搜索</button>
            </template>
            <button @click="emit('action','rename',e.path)">重命名</button>
            <button @click="emit('action','move',e.path)">移动到…</button>
            <button v-if="!e.dir" @click="emit('action','copy',e.path)">复制文章…</button>
            <button class="remove" @click="emit('action','recycle',e.path)">移入回收站</button>
          </div>
        </QMenu>
      </button>
    </div>
  </nav>
</template>
<style scoped>
.tree-heading,.node,.page-link {display:flex;align-items:center}
.tree-heading {margin-top:5px}
.tree-heading strong,.page-link span {min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.tree-heading strong {flex:1}
.icon {flex:none;width:26px;height:26px;padding:4px}
.icon svg {width:16px;height:16px}
nav {overflow:auto;scrollbar-width:thin}
.node {border-radius:6px}
.page-link {flex:1;justify-content:flex-start;gap:5px;min-width:0;text-align:left;padding:0 2px;height:100%;color:inherit}
.page-link svg {width:15px;flex:none}
.page-link i {flex:none}
.page-link:hover:not(:disabled){background:transparent}
.file {margin-left:19px}
.options {opacity:0}
.node:hover .options,.node:focus-within .options {opacity:1}
.empty-dir {font-size:12px;color:var(--muted);padding:7px}
.file-actions {display:grid;padding:6px;min-width:152px}
.file-actions button {justify-content:flex-start;height:33px}
.remove {color:#aa382a}
</style>
