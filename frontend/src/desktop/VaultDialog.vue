<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Archive, Check, Cloud, CloudDownload, CloudUpload, FolderClock, History, RefreshCw, X } from '@lucide/vue'
import type { Vault } from './vault'

const props=defineProps<{vault:Vault;name?:string}>()
const {status,running,action,error,remoteIssue,message,incoming,conflict,history,run}=props.vault
const modal=ref<HTMLDialogElement>()
const picker=ref(false)
const remote=ref(false)
const repo=ref('')
const branch=ref('knowledge')
const review=ref(false)
const commit=ref('')
const linked=computed(()=>!picker.value && !!status.value?.enabled)
const location=computed(()=>({repo:repo.value.trim(),branch:branch.value.trim()}))
const complete=computed(()=>!!location.value.repo && !!location.value.branch)
const dismissible=computed(()=>!running.value || action.value==='sync')

function open(fromPicker=false) {
  picker.value=fromPicker
  remote.value=fromPicker || !!status.value?.enabled || !!remoteIssue.value
  review.value=false
  repo.value=fromPicker?'':status.value?.repo || ''
  branch.value=fromPicker?'knowledge':status.value?.branch || 'knowledge'
  history.value=[]
  message.value=''
  modal.value?.showModal()
}

function dismiss() {
  modal.value?.close()
}

function switchTab(toCloud:boolean) {
  remote.value=toCloud
  review.value=false
  message.value=''
  error.value=''
}

watch([repo,branch],()=>{
  review.value=false
  history.value=[]
})
watch(history,list=>{commit.value=list[0] || ''})
watch(()=>props.vault.unverified.value && !running.value,waiting=>{if (waiting) dismiss()})

async function receive() {
  dismiss()
  await props.vault.receive()
  if (incoming.value && !props.vault.unverified.value && !document.querySelector('dialog[open]')) modal.value?.showModal()
}
defineExpose({open,dismiss})
</script>

<template>
  <dialog ref="modal" :aria-label="picker?'恢复或接入知识库':'备份与同步'"
    @cancel="!dismissible && $event.preventDefault()" @click.self="dismissible && dismiss()">
    <section class="card">
      <button class="icon close" :disabled="!dismissible" aria-label="关闭备份与同步" @click="dismiss"><X/></button>
      <h2>{{ picker?'恢复或接入知识库':'备份与同步' }}</h2>
      <div class="tabs" :inert="!!running">
        <button :aria-pressed="!remote" @click="switchTab(false)"><Archive/>本机备份</button>
        <button :aria-pressed="remote" @click="switchTab(true)"><Cloud/>GitHub 同步</button>
      </div>
      <div :inert="!!running">
        <template v-if="!remote">
          <section v-if="!picker" class="backup">
            <strong>{{ name }}</strong>
            <p>在库旁的「{{ name }}.backups」中创建完整快照。只备份已保存内容，不含草稿或同步设置。</p>
            <div class="line">
              <button class="primary" @click="run({action:'backup'})"><Archive/>立即备份</button>
              <label class="option">
                <input type="checkbox" :checked="status?.automatic" :disabled="!status"
                  @click.prevent="run({action:'automatic',enabled:!status?.automatic})">自动备份
              </label>
            </div>
            <p class="detail">开库及每 30 分钟检查一次，有变更时整库备份。只有访问记录变化时按日合并。旧快照不会自动清理。</p>
            <p v-if="status?.lastBackup" class="detail">上次备份 · {{ status.lastBackup }}</p>
          </section>
          <strong>核验与恢复</strong>
          <p>选择包含 manifest.json 的备份文件夹。恢复时再选择存放位置，程序会新建一个独立知识库，不覆盖原库，也不自动关联远端。</p>
          <div class="line">
            <button @click="run({action:'verify'})"><Check/>核验备份</button>
            <button @click="run({action:'restore'})"><FolderClock/>从备份恢复</button>
          </div>
        </template>

        <template v-else>
          <template v-if="linked">
            <strong>GitHub · {{ status?.repo }} / {{ status?.branch }}</strong>
            <p>开库时检查，保存后空闲约 20 秒自动同步。没有网络也能继续写作。</p>
            <div class="line">
              <button v-if="incoming && !conflict" class="primary" @click="receive"><CloudDownload/>接收变更</button>
              <button :class="{primary:!incoming}" @click="run({action:'sync'})"><RefreshCw/>立即同步</button>
              <button class="disconnect" @click="run({action:'disable'})">停用同步</button>
            </div>
            <p class="detail">
              {{ status?.pending?'上次推送待核对，请先同步。':status?.base?'已确认版本 · '+status.base.slice(0,12):'尚未确认同步版本。' }}
            </p>
            <p v-if="conflict" class="issue">两端都有变更。可先将远端版本恢复为独立库，再对照整理。</p>
            <p v-if="incoming" class="detail">接收会重新打开本机库，请先保存或处理所有草稿。</p>
          </template>
          <template v-else-if="review">
            <strong>确认上传「{{ name }}」到 GitHub？</strong>
            <p class="target">{{ location.repo }} / {{ location.branch }}</p>
            <p>这将上传已保存的笔记、附件、回收站、知识关系和访问记录。分支沿用整个仓库的可见性，公开仓库中的内容任何人都能读取。</p>
            <div class="line">
              <button @click="review=false">返回修改</button>
              <button class="primary" @click="run({action:'connect',...location})"><CloudUpload/>确认开启同步</button>
            </div>
          </template>
          <template v-else>
            <p v-if="picker">下载已有分支到新建的本地知识库，打开后继续同步。不影响原库。</p>
            <p v-else>首次发布请使用新分支。已有远端库请从「切换知识库」接入，避免混用两个库。</p>
            <div class="fields">
              <label>GitHub 仓库<input v-model="repo" placeholder="owner/repository" autocomplete="off" spellcheck="false"></label>
              <label>数据分支<input v-model="branch" autocomplete="off" spellcheck="false"></label>
            </div>
            <p class="detail">使用本机 Git 已配置的凭据。不要输入令牌或密码。</p>
            <div class="line">
              <button v-if="picker" class="primary" :disabled="!complete" @click="run({action:'join',...location})">
                <CloudDownload/>下载并接入
              </button>
              <button v-else class="primary" :disabled="!complete" @click="review=true"><CloudUpload/>开启同步</button>
            </div>
          </template>
          <div v-if="linked || picker" class="archives">
            <div class="line">
              <button :disabled="picker && !complete" @click="run({action:'history',...(picker?location:{})})"><History/>查看远端历史</button>
              <small>恢复为独立库，不改变远端。</small>
            </div>
            <div class="line" v-if="history.length">
              <select v-model="commit" aria-label="远端版本">
                <option v-for="(sha,i) in history" :key="sha" :value="sha" :title="sha">{{ i===0?'最新版本':'第 '+(i+1)+' 笔' }} · {{ sha.slice(0,12) }}</option>
              </select>
              <button :disabled="!commit" @click="run({action:'recover',commit,...(picker?location:{})})">恢复此版本</button>
            </div>
          </div>
        </template>
      </div>
      <p v-if="running" class="feedback" role="status">{{ running }}…</p>
      <p v-else-if="error" class="feedback issue" role="alert">{{ error }}</p>
      <p v-else-if="message" class="feedback" role="status">{{ message }}</p>
      <p v-if="remote && linked && !running && remoteIssue && remoteIssue!==message && remoteIssue!==error"
        class="feedback issue" role="alert">{{ remoteIssue }}</p>
      <button v-if="!picker && !running && !status" @click="props.vault.attach()">重新读取设置</button>
    </section>
  </dialog>
</template>

<style scoped>
dialog { width:min(496px,92vw) }
.card { max-width:none; max-height:89vh; overflow-wrap:anywhere }
.tabs { border-bottom:1px solid var(--line); margin:0 0 20px; gap:16px }
.tabs button { border-radius:0; border-bottom:2px solid transparent; height:38px; color:var(--muted) }
.tabs button[aria-pressed=true] { color:var(--accent); font-weight:600; border-bottom-color:var(--accent) }
.card p { font-size:13px; margin:8px 0 12px }
.card .detail,small { font-size:12px; color:var(--muted) }
.line { display:flex; align-items:center; gap:10px; flex-wrap:wrap }
.line + .line { margin-top:12px }
.line button:not(.primary) { border:1px solid var(--line) }
.line .primary:hover:not(:disabled) { background:#0c504a }
.line .disconnect { margin-left:auto; color:var(--muted) }
.option { display:flex; align-items:center; gap:5px; cursor:pointer; margin-left:auto }
.option input { accent-color:var(--accent) }
.backup { border-bottom:1px solid var(--line); padding-bottom:7px; margin-bottom:18px }
.archives { margin-top:18px; padding-top:17px; border-top:1px solid var(--line) }
.fields { display:grid; grid-template-columns:1.6fr 1fr; gap:10px }
.fields label { font-size:13px; color:var(--muted) }
input:not([type=checkbox]),select { display:block; width:100%; border:1px solid #c9dad6; border-radius:6px; padding:8px; margin:6px 0; color:var(--ink); outline-color:var(--accent) }
select { width:auto; flex:1; font:13px var(--mono) }
.card .feedback { background:var(--pale); border-radius:7px; padding:9px 12px; color:var(--accent); margin:18px 0 0 }
.card .issue { color:#a04326; background:#fff4ed }
.target { font-family:var(--mono); color:var(--accent) }
</style>
