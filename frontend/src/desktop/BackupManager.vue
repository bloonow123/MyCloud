<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { ArrowLeft, Check, FolderClock, FolderOpen, Trash2 } from '@lucide/vue'
import type { Vault } from './vault'

const props=defineProps<{vault:Vault}>()
defineEmits<{back:[]}>()
const {backups,run}=props.vault
const types={manual:'手动',auto:'自动',sync:'同步前保护',upgrade:'升级前保护'}
const selection=ref<string[]>([])
const confirming=ref(false)
const total=computed(()=>backups.value?.reduce((n,b)=>n+b.bytes,0) || 0)
const selected=computed(()=>{
  const ids=new Set(selection.value)
  return backups.value?.filter(b=>ids.has(b.id)) || []
})
const amount=computed(()=>size(selected.value.reduce((n,b)=>n+b.bytes,0)))

function size(bytes:number) {
  if (bytes<1024) return bytes+' B'
  if (bytes<1024**2) return (bytes/1024).toFixed(1)+' KiB'
  if (bytes<1024**3) return (bytes/1024**2).toFixed(1)+' MiB'
  return (bytes/1024**3).toFixed(2)+' GiB'
}

watch(backups,()=>{
  selection.value=[]
  confirming.value=false
})
</script>

<template>
  <div class="heading">
    <button @click="$emit('back')"><ArrowLeft/>返回</button>
    <strong>管理本机备份</strong>
    <button class="folder" @click="run({action:'folder'})"><FolderOpen/>打开备份目录</button>
  </div>
  <template v-if="backups">
    <p>共 {{ backups.length }} 份 · {{ size(total) }}。仅管理当前库发布的副本，恢复时另建新库。</p>
    <div v-if="backups.length" class="list" :inert="confirming">
      <div v-for="entry in backups" :key="entry.id" class="entry">
        <label>
          <input type="checkbox" v-model="selection" :value="entry.id" :aria-label="'选择 '+entry.time">
          <span><b>{{ types[entry.kind] }}</b> {{ entry.time }}
            <small>{{ entry.pages }} 页 · {{ entry.assets }} 张图 · {{ size(entry.bytes) }}</small>
          </span>
        </label>
        <button :aria-label="'核验 '+entry.time" @click="run({action:'verify',backupId:entry.id})"><Check/>核验</button>
        <button :aria-label="'恢复 '+entry.time" @click="run({action:'restore',backupId:entry.id})"><FolderClock/>恢复</button>
      </div>
    </div>
    <div v-if="selection.length" class="remove" :class="{confirming}">
      <span>{{ confirming?'永久删除':'已选' }} {{ selected.length }} 份 · {{ amount }}{{ confirming?'？此操作不可撤销。':'' }}</span>
      <button v-if="confirming" @click="confirming=false">取消</button>
      <button v-if="confirming" class="danger" @click="run({action:'removeBackups',ids:selection.slice()})">确认删除</button>
      <button v-else class="danger" @click="confirming=true"><Trash2/>删除所选</button>
    </div>
  </template>
  <button v-else @click="run({action:'backups'})">重新读取列表</button>
</template>

<style scoped>
.heading,.entry,.remove,label { display:flex; align-items:center; gap:8px }
.heading { gap:15px }
button { border:1px solid var(--mc-line) }
.folder { margin-left:auto; color:var(--mc-accent) }
p,small { font-size:12px; color:var(--mc-muted) }
p { margin:10px 0 14px }
.list { max-height:45vh; overflow:auto }
.entry { padding:11px 4px; border-top:1px solid var(--mc-line); font-size:13px }
label, .remove span { flex:1 }
label { cursor:pointer; gap:12px }
input { width:15px; height:15px; margin:0; flex:none }
b { color:var(--mc-accent); margin-right:4px }
small { display:block; margin-top:3px }
.remove { border-top:1px solid var(--mc-line); padding:12px 4px 0; font-size:13px }
.danger,.confirming { color:#962d25 }
.danger { border-color:#ebc7bd; background:#fff1ee }
.danger:hover:not(:disabled) { background:#ffe3dc; color:#962d25 }
</style>
