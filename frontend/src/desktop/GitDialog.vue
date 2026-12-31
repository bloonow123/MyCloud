<script setup lang="ts">
import { computed, nextTick, onMounted, ref, shallowRef } from 'vue'
import { call as invoke, errorMessage } from './api'
import { ArrowDown, ArrowUp, Check, FileDiff, GitBranch, GitCommitHorizontal, RefreshCw, X } from '@lucide/vue'

const props=defineProps<{session:string; dirtyCount:number; saveAll:()=>Promise<boolean>}>()
const emit=defineEmits<{close:[]; changed:[]}>()

type Change={path:string; code:string; selectable:boolean}
type State={
  initialized:boolean; branch:string; head:string; remote:string; url:string; target:string
  ahead:number|null; behind:number|null; changes:Change[]; blocked:boolean; remoteIssue:string|null; token:string
}
type Command='init'|'connect'|'commit'|'send'|'push'|'pull'|'fetch'
type Outcome={message:string;warning:boolean}
const labels:Record<Command,string>={
  init:'初始化仓库',connect:'关联远端',commit:'提交',send:'提交并推送',push:'推送',pull:'快进拉取',fetch:'检查远端',
}
const dialog=ref<HTMLDialogElement>()
const repo=shallowRef<State>()
const selected=ref(new Set<string>())
const active=ref('')
const preview=ref('')
const subject=ref('')
const url=ref('')
const busy=ref('')
const error=ref('')
const notice=ref('')
const confirm=ref<Command>()
const currentFiles=computed(()=>repo.value?.changes.filter(f=>f.selectable).map(f=>f.path)??[])
const locked=computed(()=>repo.value?.blocked || repo.value?.branch==='(detached)')
const linked=computed(()=>!!repo.value?.url && !repo.value?.remoteIssue)
const split=computed(()=>!!repo.value?.ahead && !!repo.value.behind)
const ready=computed(()=>!locked.value && !!subject.value.trim() && !!selected.value.size)
const diffLines=computed(()=>{
  // A huge diff can still be read as text without tens of thousands of spans.
  if (preview.value.length>130000) return []
  const lines=preview.value.split('\n')
  return lines.length<=2500 ? lines : []
})
function label({code,selectable}:Change) {
  if (code==='??') return '新文件'
  if (code.includes('U') || code==='AA' || code==='DD') return '冲突'
  if (code.includes('D')) return selectable?'删除':'待核对'
  if (code.includes('A')) return '新增'
  return '修改'
}
function close(){
  if (busy.value) return
  if (confirm.value) confirm.value=undefined
  else emit('close')
}
function call<T>(request:Record<string,unknown>) {
  return invoke<T>(props.session,'git_operation',{request})
}
async function load() {
  active.value=''
  preview.value=''
  try {
    const state=await call<State>({action:'status'})
    if (repo.value?.token!==state.token) selected.value.clear()
    else {
      const prior=new Map(repo.value.changes.map(f=>[f.path,f.code]))
      selected.value=new Set(state.changes
        .filter(f=>f.selectable && selected.value.has(f.path) && prior.get(f.path)===f.code)
        .map(f=>f.path))
    }
    repo.value=state
  } catch(e) {
    repo.value=undefined
    error.value=[error.value,'刷新失败：'+errorMessage(e)].filter(Boolean).join(' ')
  }
}
async function refresh() {
  if (busy.value) return
  busy.value='正在读取 Git 状态…'
  error.value=notice.value=''
  await load()
  busy.value=''
}
async function diff(file:Change) {
  if (busy.value || !repo.value || !file.selectable) return
  active.value=file.path
  preview.value=''
  busy.value='正在读取差异…'
  try {
    const result=await call<{diff:string}>({action:'diff',path:file.path,token:repo.value.token})
    preview.value=result.diff||'此文件没有可显示的文本差异。'
  } catch(e) {
    error.value=errorMessage(e)
  } finally {
    busy.value=''
  }
}
async function save() {
  if (busy.value) return
  busy.value='正在保存文章…'
  confirm.value=undefined
  error.value=notice.value=''
  try {
    const saved=await props.saveAll()
    await nextTick()
    if (saved && !props.dirtyCount) notice.value='已保存。请核对最新文件列表，选择要提交的内容。'
    else error.value='仍有内容未保存。未执行 Git 操作。'
    await load()
  } catch(e) {error.value=errorMessage(e)}
  finally {busy.value=''}
}
async function run(op:Command,accepted=false) {
  if (busy.value || !repo.value) return
  const commit=op==='commit'||op==='send'
  const upload=op==='push'||op==='send'
  if (op==='pull' && (props.dirtyCount||repo.value.changes.length)) return
  if (commit && !ready.value) return
  if (!accepted && (upload || (commit && props.dirtyCount))) {
    confirm.value=op
    return
  }
  confirm.value=undefined
  busy.value='正在'+labels[op]+'…'
  error.value=notice.value=''
  const token=repo.value.token
  const request=commit ? {
    action:'commit',token,message:subject.value,push:upload,
    files:repo.value.changes.filter(f=>selected.value.has(f.path)).map(({path,code})=>({path,code})),
  }
    : op==='init' ? {action:op}
    : op==='connect' ? {action:op,token,url:url.value.trim()}
    : {action:op,token}
  try {
    const result=await call<Outcome>(request)
    if (commit) {
      subject.value=''
      selected.value.clear()
    }
    if (op==='connect') url.value=''
    if (result.warning) error.value=result.message
    else notice.value=result.message
  } catch(e) {error.value=errorMessage(e)}
  finally {
    if (op==='pull') emit('changed')
    await load()
    busy.value=''
  }
}
onMounted(()=>{
  dialog.value!.showModal()
  void refresh()
})
</script>

<template>
  <dialog ref="dialog" class="git-dialog" aria-label="Git 版本管理" @keydown.stop @cancel.prevent="close" @click.self="close">
    <div class="git-body" :aria-busy="!!busy">
      <div class="git-head">
        <GitBranch/>
        <h2>Git 版本管理</h2>
        <span v-if="repo?.initialized" class="branch" :title="repo.head || '尚无提交'">{{ repo.branch==='(detached)'?'分离的 HEAD':repo.branch }}</span>
        <span class="stretch"/>
        <button class="icon" aria-label="刷新 Git 状态" title="刷新" :disabled="!!busy || !!confirm" @click="refresh"><RefreshCw/></button>
        <button class="icon" aria-label="关闭 Git 版本管理" title="关闭 (Esc)" :disabled="!!busy" @click="close"><X/></button>
      </div>
      <div v-if="busy" class="message" role="status">{{ busy }}</div>
      <div v-if="error" class="message warning" role="alert">{{ error }}</div>
      <div v-if="notice" class="message" role="status"><Check/>{{ notice }}</div>
      <template v-if="repo && !repo.initialized">
        <div class="welcome">
          <GitBranch :size="34"/>
          <h3>为当前目录启用 Git</h3>
          <p>把当前知识库作为独立的本地仓库。不会自动提交、上传或使用上级目录中的仓库。</p>
          <button class="primary" :disabled="!!busy" @click="run('init')">初始化仓库</button>
          <small>请先安装系统 Git 并配置提交身份。不开启 Git 也可以正常写作。</small>
        </div>
      </template>
      <template v-else-if="repo">
        <div v-if="locked" class="message warning">仓库正处于合并、变基、分离状态或存在冲突。请使用外部 Git 工具处理后刷新。</div>
        <div v-if="repo.remoteIssue" class="message warning">{{ repo.remoteIssue }}</div>
        <template v-if="confirm">
          <div class="confirm">
            <h3>{{ labels[confirm] }}</h3>
            <p v-if="confirm!=='push'">将提交勾选的 {{ selected.size }} 个文件当前的磁盘内容。未保存的编辑不会包含在提交中。</p>
            <p v-if="confirm!=='commit'">将当前分支尚未推送的提交发送到 <b>{{ repo.remote }}/{{ repo.target }}</b>。未跟踪、未提交的文件不会上传。</p>
            <code v-if="confirm!=='commit'">{{ repo.url }}</code>
            <div class="confirm-actions">
              <button @click="close">取消</button>
              <button v-if="dirtyCount && confirm!=='push'" class="soft" @click="save">保存全部后重新核对</button>
              <button class="primary" @click="run(confirm,true)">{{ confirm==='commit'?'仅提交已保存内容':'确认'+labels[confirm] }}</button>
            </div>
          </div>
        </template>
        <template v-else>
          <div v-if="dirtyCount" class="message warning">
            <span class="stretch">{{ dirtyCount }} 篇文章未保存。Git 只处理磁盘文件，拉取前请先保存。</span>
            <button :disabled="!!busy" class="soft" @click="save">保存全部</button>
          </div>
          <div v-if="linked" class="remote">
            <div class="tracking">
              <strong :title="repo.url">{{ repo.remote }}/{{ repo.target }}</strong>
              <small :title="repo.url">{{ repo.url }}</small>
              <small v-if="repo.ahead!==null && repo.behind!==null" :class="{split}">上次已知 · 领先 {{ repo.ahead }} · 落后 {{ repo.behind }}{{ split?' · 已分叉':'' }}</small>
              <small v-else>尚无远端比较结果</small>
            </div>
            <button class="soft" :disabled="!!busy||locked" @click="run('fetch')"><RefreshCw/>检查远端</button>
            <button class="soft" :disabled="!!busy||locked||!!dirtyCount||!!repo.changes.length" :title="dirtyCount||repo.changes.length?'请先处理未保存和未提交的变化':'仅允许快进更新'" @click="run('pull')"><ArrowDown/>快进拉取</button>
            <button class="soft" :disabled="!!busy||locked||!repo.head" @click="run('push')"><ArrowUp/>推送</button>
          </div>
          <form v-else-if="!repo.remoteIssue && !locked" class="remote" @submit.prevent="run('connect')">
            <div class="tracking">
              <input v-model="url" aria-label="Git 远端地址" placeholder="远端地址 · HTTPS、SSH 或本地绝对路径" autocomplete="off" spellcheck="false" :disabled="!!busy"/>
              <small>仅关联可信仓库。使用系统 Git 凭据，不在地址中填写口令或令牌。</small>
            </div>
            <button type="submit" class="soft" :disabled="!!busy || !url.trim()">关联远端</button>
          </form>
          <div v-if="repo.changes.length" class="changes">
            <div class="file-list">
              <label class="check-all">
                <input type="checkbox" aria-label="选择全部可提交文件" :checked="!!selected.size&&selected.size===currentFiles.length"
                  :indeterminate="!!selected.size&&selected.size<currentFiles.length" :disabled="!!busy||!!locked||!currentFiles.length"
                  @change="selected=new Set(($event.target as HTMLInputElement).checked?currentFiles:[])"/>
                变更 {{ repo.changes.length }} · 已选 {{ selected.size }}
              </label>
              <div v-for="file in repo.changes" :key="file.path" class="file" :class="{active:active===file.path}">
                <input v-model="selected" type="checkbox" :value="file.path" :aria-label="'提交 '+file.path" :disabled="!!busy||locked||!file.selectable"/>
                <button type="button" :title="file.path+' · '+file.code" :aria-pressed="active===file.path" :disabled="!!busy||!file.selectable" @click="diff(file)">
                  <span :class="{remove:file.code.includes('D')}">{{ label(file) }}</span>
                  <span>{{ file.path }}</span>
                </button>
              </div>
              <small v-if="currentFiles.length<repo.changes.length" class="exception">冲突、部分暂存、嵌套仓库及无法确认已从磁盘删除的文件，请使用外部 Git 工具处理。</small>
            </div>
            <div class="diff">
              <template v-if="active">
                <div class="diff-title" :title="active">{{ active }}</div>
                <pre v-if="diffLines.length" :key="active" tabindex="0"><span v-for="(line,i) in diffLines" :key="i" :class="{plus:line.startsWith('+'),minus:line.startsWith('-'),hunk:line.startsWith('@@')}">{{ line || ' ' }}</span></pre>
                <pre v-else :key="'plain:'+active" tabindex="0">{{ preview }}</pre>
              </template>
              <div v-else class="empty-diff"><FileDiff :size="25"/>点文件名查看差异，勾选要提交的文件</div>
            </div>
          </div>
          <div v-else class="welcome">
            <Check :size="32"/>
            <h3>工作区干净</h3>
            <p v-if="!repo.head">当前分支尚无提交。首次拉取时，目录中除 .git 外不能有其他内容，包括被忽略的文件。</p>
            <p v-else>没有可提交的磁盘变更。检查远端后可查看分支进度。</p>
          </div>
          <div v-if="repo.changes.length" class="commit">
            <input v-model="subject" aria-label="提交说明" placeholder="填写提交说明" maxlength="500" :disabled="!!busy||locked"/>
            <button class="soft" :disabled="!!busy||!ready" @click="run('commit')"><GitCommitHorizontal/>提交</button>
            <button class="primary" :disabled="!!busy||!linked||!ready" @click="run('send')"><ArrowUp/>提交并推送</button>
          </div>
          <small class="hint">仅提交勾选文件当前的磁盘版本。快进拉取要求工作区干净；分叉与冲突请在外部 Git 工具中处理。</small>
        </template>
      </template>
    </div>
  </dialog>
</template>

<style scoped>
.git-dialog { color:var(--ink); background:var(--mc-paper,#fcfbf8); width:min(880px,95vw); max-height:92dvh; margin:auto; padding:0; border:none; border-radius:14px; box-shadow:0 18px 60px #163c3330 }
.git-dialog::backdrop { background:#173a3445 }
.git-body { padding:18px 22px 15px; display:flex; flex-direction:column; gap:12px; font-size:14px; line-height:1.5 }
.git-body :is(h2,h3,p) { margin:0; letter-spacing:normal }
.git-head,.remote,.confirm-actions,.commit,.file,.check-all,.message { display:flex; align-items:center; gap:8px }
.git-head { gap:6px }
.git-head>svg { color:var(--accent); width:20px }
.git-head h2 { font-size:18px; font-weight:650 }
.git-head .branch { padding:3px 10px; margin-left:6px; max-width:50%; border-radius:8px; color:var(--accent); background:var(--pale); font:13px/1.45 var(--mono) }
.stretch,.commit input { flex:1; min-width:0 }
.git-body small,.welcome p { color:var(--muted) }
.git-body small { font-size:12px }
.message { background:#e7f3ec; color:#245a4c; padding:8px 12px; border-radius:7px; font-size:13px; overflow-wrap:anywhere }
.message svg { flex:none; width:16px }
.warning { background:#fdf0e0; color:#884d1f }
.git-body .soft { color:var(--accent); background:var(--mc-side,#eff5f1); border:1px solid var(--line) }
.git-body .soft:hover:enabled { background:var(--pale) }
.git-body input:not([type=checkbox]) { height:35px; background:#fff; border-radius:7px; border:1px solid var(--line); padding:5px 10px; min-width:0; color:var(--ink) }
.git-body input:focus { outline:2px solid var(--accent); outline-offset:-1px }
.welcome,.confirm { display:grid; justify-items:center; gap:14px; padding:32px 34px 35px; text-align:center }
.welcome svg { color:var(--accent) }
.git-body h3 { font-size:17px; font-weight:600 }
.confirm code { background:var(--sidebar); color:var(--accent); max-width:100%; overflow-wrap:anywhere; padding:7px 12px; border-radius:7px }
.confirm-actions { justify-content:center; flex-wrap:wrap; margin-top:7px }
.remote { border-top:1px solid var(--line); padding-top:12px }
.tracking { flex:1; min-width:0; display:flex; flex-direction:column; gap:2px }
.git-head .branch,.tracking strong,.tracking small,.diff-title,.file button span:last-child { overflow:hidden; white-space:nowrap; text-overflow:ellipsis }
.tracking strong { font-weight:600; color:var(--accent) }
.tracking .split { color:#923d2a }
.changes { height:clamp(170px,calc(90dvh - 320px),354px); display:grid; grid-template-columns:34% 1fr; border:1px solid var(--line); border-radius:9px; background:#fff; overflow:hidden }
.file-list { border-right:1px solid var(--line); overflow:auto }
.check-all,.diff-title { position:sticky; top:0; z-index:1; background:var(--mc-side,#eff5f1); padding:0 10px; font-size:13px; line-height:34px; font-weight:600 }
.check-all,.file { gap:5px; cursor:pointer }
.file { padding:0 0 0 10px }
.file:hover,.file.active { background:var(--pale) }
.file button { justify-content:flex-start; font-size:13px; text-align:left; min-width:0; flex:1; padding:0 6px; height:32px; border-radius:0 }
.file button span:first-child { width:38px; flex:none; font-size:12px; color:var(--accent) }
.file button span.remove { color:#984338 }
.git-body input[type=checkbox] { flex:none; width:14px; height:14px; margin:0 2px; accent-color:var(--accent) }
.exception { display:block; padding:8px 12px }
.diff { display:flex; flex-direction:column; min-height:0; min-width:0; overflow:hidden }
.diff-title { flex:none }
.diff pre { flex:1; margin:0; padding:8px 0; overflow:auto; font:13px/1.65 var(--mono); white-space:pre-wrap; overflow-wrap:anywhere; tab-size:4 }
.diff pre span { display:block; padding-inline:10px }
.plus { color:#185842; background:#e5f6eb }
.minus { color:#8d3227; background:#fcedeb }
.hunk { color:#315e88; background:#eaf3fb }
.empty-diff { margin:auto; color:var(--muted); text-align:center; font-size:13px; padding:10px }
.empty-diff svg { display:block; margin:0 auto 9px }
@media (max-height:640px) {
  .git-body { padding:12px 16px; gap:9px }
  .remote { padding-top:9px }
  .hint { font-size:11px }
}
</style>
