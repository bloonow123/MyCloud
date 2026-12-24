<script setup lang="ts">
import { computed, ref } from 'vue'
import { ArrowLeft, FileText, FolderClock } from '@lucide/vue'
import type { Side, Vault } from './vault'
import VaultDiff from './VaultDiff.vue'

const props=defineProps<{vault:Vault}>()
defineEmits<{back:[];later:[]}>()
const {review,diff,incoming,run,receive}=props.vault
const confirming=ref(false)
const visible=ref(80)
const rows=computed(()=>{
  const plan=review.value
  if (!plan) return []
  const priority=(c:typeof plan.changes[number])=>c.removed?0:c.conflict?1:2
  return [...plan.changes].sort((a,b)=>priority(a)-priority(b))
})
const unresolved=computed(()=>review.value?.mode==='merge'
  ? rows.value.filter(c=>c.conflict && !review.value?.choices[c.id]).length : 0)
const confirmLabel=computed(()=>review.value?.mode==='merge'?'确认合并':review.value?.mode==='local'?'确认保留本机并上传':'确认采用云端')
const options={merge:'按建议合并',remote:'整份采用云端',local:'整份保留本机'}

function update(mode:Side|'merge',id?:string,side?:Side) {
  const plan=review.value
  if (!plan || (!id && mode===plan.mode)) return
  const choices=id && side?{...plan.choices,[id]:side}:{}
  void run({action:'preview',commit:incoming.value,token:plan.token,mode,choices})
}

function compare(item:string) {
  if (diff.value?.id===item) diff.value=undefined
  else void run({action:'diff',commit:incoming.value,item})
}
</script>

<template>
  <template v-if="review">
    <div class="heading">
      <button class="back" @click="$emit('back')"><ArrowLeft/>返回</button>
      <strong>{{ rows.length }} 项差异</strong>
      <small>云端 · {{ review.device || '未知设备' }} · {{ incoming.slice(0,10) }}</small>
    </div>
    <div class="options" :inert="confirming">
      <template v-for="(title,mode) in options" :key="mode">
        <button v-if="mode!=='merge' || review.diverged" :aria-pressed="mode===review.mode" @click="update(mode)">{{ title }}</button>
      </template>
    </div>
    <p v-if="review.mode==='merge'">按上次共同版本比较。正文冲突按整篇取舍，不能逐行拼接。</p>
    <p v-else-if="review.mode==='local'" class="risk">将舍弃云端独有的更改，并追加本机版本。原云端版本仍可从历史恢复。</p>
    <p v-else>应用后本机内容以云端为准，未选中的本机更改将不再保留在工作库中。</p>
    <div class="changes" :inert="confirming">
      <section v-for="entry in rows.slice(0,visible)" :key="entry.id">
        <div class="heading">
          <strong>{{ entry.title }}</strong>
          <span v-if="entry.removed" class="risk">涉及移除</span>
          <button v-if="entry.body" :aria-expanded="diff?.id===entry.id" @click="compare(entry.id)">
            <FileText/>{{ diff?.id===entry.id?'收起正文':'对照正文' }}
          </button>
        </div>
        <div class="columns">
          <span>本机 · {{ entry.local || '无变化' }}</span>
          <span>云端 · {{ entry.remote || '无变化' }}</span>
        </div>
        <VaultDiff v-if="diff && diff.id===entry.id" :key="diff.id" :text="diff"/>
        <div class="result">
          <span :class="{risk:entry.removed || entry.conflict}">{{ entry.result || '请选择要保留的版本' }}</span>
          <template v-if="review.mode==='merge' && entry.conflict">
            <button :aria-pressed="review.choices[entry.id]==='local'" @click="update('merge',entry.id,'local')">保留本机</button>
            <button :aria-pressed="review.choices[entry.id]==='remote'" @click="update('merge',entry.id,'remote')">保留云端</button>
          </template>
        </div>
      </section>
      <button v-if="visible<rows.length" @click="visible+=80">显示更多（剩余 {{ rows.length-visible }} 项）</button>
    </div>
    <p role="status" v-if="unresolved" class="risk">还有 {{ unresolved }} 处冲突需要选择保留哪一侧。</p>
    <p role="alert" v-else-if="review.blocked" class="risk">{{ review.blocked }}</p>
    <p v-else-if="confirming">确认以上取舍？改动本机前将先创建保护备份。请先处理所有未保存的草稿。</p>
    <div class="controls">
      <template v-if="confirming">
        <button @click="confirming=false">返回修改</button>
        <button class="primary" @click="confirming=false;receive()">{{ confirmLabel }}</button>
      </template>
      <template v-else>
        <button @click="run({action:'recover',commit:incoming})"><FolderClock/>云端恢复为独立库</button>
        <button @click="$emit('later')">稍后处理</button>
        <button :disabled="!!review.blocked || unresolved>0" class="primary" @click="confirming=true">核对结果</button>
      </template>
    </div>
  </template>
</template>

<style scoped>
.heading,.result,.options,.controls { display:flex; align-items:center; gap:8px }
.heading strong { flex:1; font-size:14px }
small,p,.columns,.result { font-size:12px; color:var(--mc-muted) }
p { margin:10px 0 }
.options { margin-top:14px; padding:4px; background:var(--mc-side); border-radius:8px }
.options button { flex:1; height:32px }
button[aria-pressed=true] { background:var(--mc-selected); color:var(--mc-accent); font-weight:600 }
button:not(.primary) { font-size:13px; color:var(--mc-accent) }
.controls button:not(.primary),.result button { border:1px solid var(--mc-line) }
.changes { border-block:1px solid var(--mc-line); max-height:42vh; overflow-y:auto; min-height:90px }
section { padding:10px 8px }
section+section { border-top:1px solid var(--mc-line) }
.columns { display:grid; grid-template-columns:1fr 1fr; gap:12px; margin:4px 0 }
.result { color:var(--mc-accent) }
.result span { flex:1 }
section button { height:27px }
.risk { font-size:12px; color:#923f26 }
.controls { justify-content:flex-end; flex-wrap:wrap; margin-top:14px }
.controls button:first-child:nth-last-child(3) { margin-right:auto }
@media(max-height:650px) {
  .changes { max-height:34vh }
  .options,.controls { margin-top:8px }
}
</style>
