<script setup lang="ts">
import {onMounted,ref} from 'vue'
import {X} from '@lucide/vue'
const props=defineProps<{title:string;busy?:boolean;wide?:boolean}>()
const emit=defineEmits<{close:[]}>()
const box=ref<HTMLDialogElement>()
onMounted(()=>box.value?.showModal())
function dismiss(){if(!props.busy) emit('close')}
</script>
<template>
  <dialog ref="box" :aria-label="title" :class="{wide}" @cancel.prevent="dismiss">
    <div class="card">
      <button type="button" class="icon close" aria-label="关闭窗口" :disabled="busy" @click="dismiss"><X/></button>
      <h2>{{title}}</h2>
      <slot/>
    </div>
  </dialog>
</template>
<style scoped>
dialog {width:min(475px,92vw);background:var(--mc-paper);box-shadow:0 24px 68px #173a3033}
.wide {width:min(760px,92vw)}
.card {max-width:none;max-height:88vh;overflow:auto}
h2 {margin-right:24px;font-weight:600}
:deep(input:not([type=checkbox])),:deep(select) {font:inherit;width:100%;padding:8px 10px;background:white;border:1px solid #ccdad3;border-radius:7px;outline-color:var(--accent);color:var(--ink)}
:deep(label) {display:block;margin:12px 0 7px;font-size:13px}
:deep(small) {color:var(--muted)}
:deep([role=alert]) {font-size:13px;color:#a84027;white-space:pre-wrap;margin-top:10px;overflow-wrap:anywhere}
:deep(p) {overflow-wrap:anywhere;white-space:pre-line}
</style>
