<script setup lang="ts">
import { reactive, ref } from 'vue'
import type { Settings } from './vault'

const props=defineProps<{current:Settings;cloud:boolean}>()
const emit=defineEmits<{save:[settings:Settings]}>()
const details=ref<HTMLDetailsElement>()
const {backupMinutes,cleanup,keepAuto,keepSync,upload,uploadMinutes}=props.current
const form=reactive({backupMinutes,cleanup,keepAuto,keepSync,upload,uploadMinutes})

function apply() {
  const s=props.current
  // Only submit the fields this tab edits. A hidden field may still contain
  // an unfinished number if the user just turned the corresponding rule off.
  emit('save',{
    backupMinutes:props.cloud?s.backupMinutes:form.backupMinutes,
    cleanup:props.cloud?s.cleanup:form.cleanup,
    keepAuto:props.cloud || !form.cleanup?s.keepAuto:form.keepAuto,
    keepSync:props.cloud || !form.cleanup?s.keepSync:form.keepSync,
    upload:props.cloud?form.upload:s.upload,
    uploadMinutes:props.cloud && form.upload==='timed'?form.uploadMinutes:s.uploadMinutes,
  })
  if (details.value) details.value.open=false
}
</script>

<template>
  <details ref="details">
    <summary>{{ cloud?'上传策略':'备份间隔与清理策略' }}</summary>
    <form @submit.prevent="apply">
      <template v-if="cloud">
        <label>上传时机
          <select v-model="form.upload">
            <option value="exit">退出或切库时</option>
            <option value="timed">定时，退出或切库时补查</option>
            <option value="manual">仅手动</option>
          </select>
        </label>
        <label v-if="form.upload==='timed'">每 <input required type="number" aria-label="上传间隔" min="1" max="1440" v-model.number="form.uploadMinutes"> 分钟</label>
        <small>开库只检查，不自动接收。退出或切库最多等 15 秒；换机前请核实整库是否已同步。</small>
      </template>
      <template v-else>
        <label>自动备份间隔 <input required type="number" aria-label="自动备份间隔" min="1" max="1440" v-model.number="form.backupMinutes"> 分钟</label>
        <label><input type="checkbox" v-model="form.cleanup">自动清理</label>
        <div v-if="form.cleanup" class="limits">
          <label>自动备份保留 <input required type="number" aria-label="自动备份保留份数" min="1" max="100" v-model.number="form.keepAuto"> 份</label>
          <label>同步前保护保留 <input required type="number" aria-label="同步前保护保留份数" min="1" max="100" v-model.number="form.keepSync"> 份</label>
        </div>
        <small>只在同类新备份成功、保护任务结束后清理。手动备份与升级前保护不会自动删除。</small>
      </template>
      <button class="primary" type="submit">应用策略</button>
    </form>
  </details>
</template>

<style scoped>
details { margin:12px 0 0; font-size:13px; color:var(--mc-accent) }
summary { display:list-item; width:fit-content; cursor:pointer }
form,.limits,label { display:flex; align-items:center; flex-wrap:wrap; gap:10px 20px }
form { background:var(--mc-side); color:var(--mc-ink); padding:12px 16px; border-radius:9px; margin-top:8px }
label { gap:6px }
input[type=checkbox] { width:15px; height:15px; margin:0 }
input[type=number],select { border:1px solid #c2d5cc; border-radius:5px; color:inherit; padding:5px; font:inherit }
input[type=number] { width:70px }
small { font-size:12px; color:var(--mc-muted); max-width:340px; flex:1 1 235px }
button { margin-left:auto; height:30px }
</style>
