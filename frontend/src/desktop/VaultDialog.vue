<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Archive, Check, Cloud, CloudDownload, CloudUpload, FileDown, FolderClock, History, RefreshCw, X } from '@lucide/vue'
import type { Vault } from './vault'
import VaultSettings from './VaultSettings.vue'
import BackupManager from './BackupManager.vue'
import VaultReview from './VaultReview.vue'

const props=defineProps<{vault:Vault;name?:string}>()
const emit=defineEmits<{later:[]}>()
const {status,running,action,commandError,backupIssue,cleanupIssue,remoteIssue,message,incoming,history,run}=props.vault
const manage=ref(false)
const comparing=ref(false)
const visible=ref(false)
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
const dismissible=computed(()=>!running.value || ['sync','check','connect'].includes(action.value || ''))

function open(source?:'backup'|'github') {
  visible.value=true
  picker.value=source!==undefined
  manage.value=false
  comparing.value=!picker.value && !!props.vault.review.value
  remote.value=source ? source==='github' : !!(status.value?.enabled || status.value?.pending || remoteIssue.value)
  review.value=false
  repo.value=picker.value?'':status.value?.repo || ''
  branch.value=picker.value?'knowledge':status.value?.branch || 'knowledge'
  history.value=[]
  message.value=''
  modal.value?.showModal()
}

function dismiss() {
  modal.value?.close()
}

function closed() {
  if (modal.value?.open) return
  visible.value=comparing.value=manage.value=false
  // Dismiss only this dialog's command error, not a failed background
  // backup, pending hand-off, or an error reported after the dialog closed.
  if (!running.value && !props.vault.unverified.value) commandError.value=''
  props.vault.diff.value=undefined
}

function switchTab(toCloud:boolean) {
  if (remote.value===toCloud) return
  remote.value=toCloud
  review.value=false
  message.value=''
  commandError.value=''
}

watch([repo,branch],()=>{
  review.value=false
  history.value=[]
})
watch(linked,enabled=>{
  if (enabled || picker.value || !status.value) return
  review.value=false
  repo.value=status.value.repo
  branch.value=status.value.branch
})
watch(()=>props.vault.review.value,plan=>{if (!plan) comparing.value=false})
watch(history,list=>{commit.value=list[0] || ''})
watch(()=>props.vault.unverified.value && !running.value,waiting=>{if (waiting) dismiss()})

async function compare() {
  if (!props.vault.review.value) await run({action:'check'})
  comparing.value=!!props.vault.review.value
}

async function toggleAutomatic(event:Event) {
  const input=event.currentTarget as HTMLInputElement
  await run({action:'automatic',enabled:input.checked})
  input.checked=!!status.value?.automatic
}

defineExpose({open,dismiss})
</script>

<template>
  <dialog ref="modal" class="vault-dialog" :class="{wide:comparing || manage}" :aria-label="picker?'恢复或接入知识库':'备份与同步'"
    @close="closed" @cancel="!dismissible && $event.preventDefault()" @click.self="dismissible && dismiss()">
    <section class="card">
      <button class="icon close" :disabled="!dismissible" aria-label="关闭备份与同步" @click="dismiss"><X/></button>
      <h2>{{ picker?'恢复或接入知识库':'备份与同步' }}</h2>
      <div v-if="!manage && !comparing" class="tabs" :inert="!!running">
        <button :aria-pressed="!remote" @click="switchTab(false)"><Archive/>本机备份</button>
        <button :aria-pressed="remote" @click="switchTab(true)"><Cloud/>云端同步</button>
      </div>
      <div v-if="visible" class="contents" :class="{subview:manage || comparing}" :inert="!!running">
        <BackupManager v-if="manage" :vault="vault" @back="manage=false"/>
        <VaultReview v-else-if="comparing" :vault="vault" @back="comparing=false" @later="emit('later'); dismiss()"/>
        <template v-else-if="!remote">
          <section v-if="!picker" class="backup">
            <strong>{{ name }}</strong>
            <p>存放在库旁的「{{ name }}.backups」中，不含草稿或同步设置。</p>
            <div class="line">
              <button class="primary" @click="run({action:'backup'})"><Archive/>立即备份</button>
              <button @click="manage=true;run({action:'backups'})"><FolderClock/>管理本机备份</button>
              <label class="option">
                <input type="checkbox" :checked="status?.automatic" :disabled="!status"
                  @change="toggleAutomatic">自动备份
              </label>
            </div>
            <p v-if="status" class="detail">
              <template v-if="status.automatic">开库及每 {{ status.backupMinutes }} 分钟检查一次，有正式内容变更才备份。</template>
              <template v-else>自动备份未开启。</template>
              {{ status.cleanup?'自动清理已开启。':'不会自动清理。' }}
            </p>
            <p v-if="status?.lastBackup" class="detail">上次备份 · {{ status.lastBackup }}</p>
            <VaultSettings v-if="status" :current="status" :cloud="false" @save="run({action:'settings',...$event})"/>
          </section>
          <section v-if="!picker" class="backup">
            <strong>独立阅读副本</strong>
            <p>导出已保存的活跃页面、引用图片和知识索引。恢复原库请用整库快照。</p>
            <div class="line"><button @click="run({action:'export'})"><FileDown/>导出 Markdown</button></div>
          </section>
          <strong>恢复为独立知识库</strong>
          <p>先选含有 manifest.json 的备份目录，再选恢复位置。新库不覆盖原库，也不关联远端。</p>
          <div class="line">
            <button @click="run({action:'verify'})"><Check/>核验备份</button>
            <button :class="{primary:picker}" @click="run({action:'restore'})"><FolderClock/>从备份恢复</button>
          </div>
        </template>

        <p v-else-if="!picker && status?.syncUnavailable" class="issue" role="alert">
          无法核实本机同步配置或缓存目录。已暂停云端操作，未清除待核记录。本机备份和导出仍可用。
        </p>
        <template v-else>
          <template v-if="linked">
            <strong class="target">{{ status?.repo }} / {{ status?.branch }}</strong>
            <p>开库只检查，云端更新由你确认。
              <template v-if="status?.upload==='manual'">仅手动上传。</template>
              <template v-else-if="status?.upload==='timed'">每 {{ status.uploadMinutes }} 分钟及退出或切库时上传。</template>
              <template v-else>退出或切库时上传。</template>
              离线仍可保存到本机。
            </p>
            <div class="line">
              <button v-if="incoming" class="primary" @click="compare"><CloudDownload/>{{ vault.review.value?'查看差异':'重新检查差异' }}</button>
              <button v-if="!incoming" class="primary" @click="run({action:'sync'})"><RefreshCw/>立即同步</button>
              <button class="disconnect" @click="run({action:'disable'})">停用同步</button>
            </div>
            <p v-if="status?.pending" class="detail">上次推送结果待核对。「立即同步」会先核对原提交。</p>
            <p v-else class="detail">{{ status?.base?'上次核对版本 · '+status.base.slice(0,12):'尚未确认同步版本。' }}</p>
            <p v-if="incoming" class="detail">{{ vault.review.value?'云端有新版本，自动同步已暂停。':'上次对比已失效，请重新检查。' }}接收前需先保存或处理所有草稿。</p>
            <VaultSettings v-if="status" :current="status" cloud @save="run({action:'settings',...$event})"/>
          </template>
          <template v-else-if="review">
            <strong>确认将「{{ name }}」同步到 GitHub？</strong>
            <p class="target">{{ location.repo }} / {{ location.branch }}</p>
            <p>上传范围包括已保存的笔记、附件、回收站、知识关系和访问汇总，不含草稿。版本信息会显示系统电脑名。</p>
            <p class="issue">同步内容未加密，分支沿用仓库的可见性。公开仓库中的内容任何人都能读取。</p>
            <div class="line">
              <button @click="review=false">返回修改</button>
              <button class="primary" @click="run({action:'connect',...location})"><CloudUpload/>确认开启同步</button>
            </div>
          </template>
          <template v-else>
            <template v-if="picker">
              <strong>接入已有数据分支</strong>
              <p>下载到新的本地知识库，打开后继续与该分支同步。不覆盖原库。</p>
            </template>
            <template v-else-if="status?.pending">
              <strong>上次推送结果待核对</strong>
              <p>请先对原分支重新开启同步，核对原提交后才能更换目标。</p>
            </template>
            <template v-else>
              <strong>{{ status?.base?'重新开启同步':'首次发布到 GitHub' }}</strong>
              <p v-if="status?.base">保留原目标可继续同步。若要另行发布，请填写尚不存在的新分支。</p>
              <p v-else>请填写尚不存在的新分支。已有远端库请从「切换知识库 → 从 GitHub 接入」下载。</p>
            </template>
            <div class="fields">
              <label>GitHub 仓库<input v-model="repo" :readonly="!picker && status?.pending" placeholder="owner/repository" autocomplete="off" spellcheck="false"></label>
              <label>数据分支<input v-model="branch" :readonly="!picker && status?.pending" autocomplete="off" spellcheck="false"></label>
            </div>
            <p class="detail">使用本机 Git 已配置的凭据。不要输入令牌或密码。</p>
            <div class="line">
              <button v-if="picker" class="primary" :disabled="!complete" @click="run({action:'join',...location})">
                <CloudDownload/>下载并接入
              </button>
              <button v-else class="primary" :disabled="!complete || !status" @click="review=true"><CloudUpload/>核对上传内容</button>
            </div>
          </template>
          <div v-if="linked || picker" class="archives">
            <div class="line">
              <button :disabled="picker && !complete" @click="run({action:'history',...(picker?location:{})})"><History/>查看远端历史</button>
              <small>只恢复副本，不关联或修改远端。</small>
            </div>
            <div class="line" v-if="history.length">
              <select v-model="commit" aria-label="远端版本">
                <option v-for="(sha,i) in history" :key="sha" :value="sha" :title="sha">{{ i===0?'最新版本':'第 '+(i+1)+' 笔' }} · {{ sha.slice(0,12) }}</option>
              </select>
              <button :disabled="!commit" @click="run({action:'recover',commit,...(picker?location:{})})">恢复为独立库</button>
            </div>
          </div>
        </template>
      </div>
      <div class="feedback">
        <p v-if="running" role="status">{{ running }}…</p>
        <p v-else-if="commandError" class="issue" role="alert">{{ commandError }}</p>
        <p v-else-if="message" :class="{issue:message===remoteIssue}" role="status">{{ message }}</p>
        <p v-if="!picker && backupIssue" class="issue" role="alert">{{ backupIssue }}</p>
        <p v-if="!picker && cleanupIssue" class="issue" role="alert">{{ cleanupIssue }}</p>
        <p v-if="remote && !picker && !running && remoteIssue && remoteIssue!==message && remoteIssue!==commandError"
          class="issue" role="alert">{{ remoteIssue }}</p>
        <button v-if="!picker && !running && (!status || status.syncUnavailable)" @click="props.vault.attach()">重新读取设置</button>
      </div>
    </section>
  </dialog>
</template>

<style scoped>
dialog { width:min(560px,92vw) }
dialog.wide { width:min(800px,94vw) }
.card {
  display:flex; flex-direction:column; max-width:none; max-height:90vh;
  overflow-wrap:anywhere; background:var(--mc-paper); color:var(--mc-ink);
}
.tabs {
  flex:none; max-width:none; gap:4px; padding:4px; background:var(--mc-side);
  border:1px solid var(--mc-line); border-radius:9px; margin-bottom:16px;
}
.tabs button { flex:1; height:32px; color:var(--mc-muted) }
.tabs button[aria-pressed=true] { color:var(--mc-accent); font-weight:600; background:var(--mc-selected) }
.contents { overflow:auto; padding:4px; margin:-4px }
.subview { display:flex; flex-direction:column }
.card p { font-size:13px; margin:6px 0 12px; color:var(--mc-muted) }
.card .detail,small { font-size:12px; color:var(--mc-muted) }
.card .detail:last-child { margin-bottom:0 }
.line { display:flex; align-items:center; gap:10px; flex-wrap:wrap }
.line + .line { margin-top:12px }
.line button:not(.primary) { border:1px solid var(--mc-line) }
.line button:not(.primary):hover:not(:disabled) { background:var(--mc-side) }
.line .primary:hover:not(:disabled) { background:#0c504a }
.line .disconnect { margin-left:auto; color:var(--mc-muted) }
.option { display:flex; align-items:center; gap:5px; cursor:pointer; margin-left:auto }
.option input { accent-color:var(--mc-accent); width:15px; height:15px }
.backup { border-bottom:1px solid var(--mc-line); padding-bottom:15px; margin-bottom:15px }
.archives { margin-top:16px; padding-top:16px; border-top:1px solid var(--mc-line) }
.fields { display:grid; grid-template-columns:1.6fr 1fr; gap:12px }
.fields label { min-width:0; font-size:13px; color:var(--mc-muted) }
input:not([type=checkbox]),select {
  display:block; width:100%; border:1px solid var(--mc-line); border-radius:6px; padding:8px; margin-top:5px;
  background:white; color:var(--mc-ink); outline-color:var(--mc-accent);
}
input[readonly] { background:var(--mc-side); color:var(--mc-muted) }
select { width:auto; flex:1; font:13px var(--mono) }
.feedback { flex:none; max-height:23vh; overflow:auto }
.feedback p { background:var(--mc-selected); border-radius:7px; padding:9px 12px; color:var(--mc-accent); margin:14px 0 0 }
.card .issue { color:#893c21; background:#fff0e5; border-radius:7px; padding:9px 12px }
.card .target { font-family:var(--mono); color:var(--mc-accent) }
@media (max-height:640px) {
  .card { padding:18px 22px }
  .tabs,.card h2 { margin-bottom:12px }
  .backup { padding-bottom:12px; margin-bottom:12px }
  .archives { margin-top:12px; padding-top:12px }
}
</style>
