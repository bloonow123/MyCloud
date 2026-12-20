import { computed, ref, shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import type { Page } from '../tree'

export type Library={id:string;name:string;pages:Page[];treeVersion:number}

// A fast-forward never changes the bytes behind an unchanged revision.
// Reuse those editor instances, but never reuse a tab across library IDs.
export function sameRevision(library:string|undefined,opened:Map<string,{revision:number}>,next:Library) {
  const keep=new Set<string>()
  if (library===next.id) {
    for (const page of next.pages) {
      if (opened.get(page.id)?.revision===page.revision) keep.add(page.id)
    }
  }
  return keep
}

type Status={
  repo:string;branch:string;enabled:boolean;automatic:boolean
  lastBackup:string|null;base:string|null;pending:boolean
}
type Remote={repo:string;branch:string}
type Command=
  | {action:'status'|'sync'|'backup'|'export'|'autoBackup'|'disable'|'verify'|'restore'}
  | {action:'automatic';enabled:boolean}
  | {action:'apply';commit:string}
  | ({action:'connect'|'join'} & Remote)
  | ({action:'history'} & Partial<Remote>)
  | ({action:'recover';commit:string} & Partial<Remote>)
type Reply={
  status?:Status;message?:string;incoming?:string;library?:Library
  history?:string[];cancelled?:boolean;conflict?:boolean;changed?:boolean;backedUp?:boolean
}
type Host={
  current:()=>string|null
  load:(library:Library)=>Promise<void>
  beforeJoin:()=>Promise<void>
  paused:()=>boolean
  blocked:()=>string
  draft:(library:string)=>Promise<string|undefined>
}

const actions={
  status:'读取设置',backup:'备份中',export:'导出 Markdown 中',autoBackup:'自动备份',verify:'核验备份',restore:'恢复到新库',
  automatic:'保存设置',disable:'停用同步',connect:'连接 GitHub',join:'接入新库',sync:'同步中',
  apply:'接收变更',history:'读取历史',recover:'恢复历史版本',
}

function explain(error:unknown) {
  return error instanceof Error ? error.message : String(error)
}

export function useVault(host:Host) {
  const action=ref<Command['action']>()
  const status=shallowRef<Status>()
  const message=ref('')
  const commandError=ref('')
  const backupIssue=ref('')
  const error=computed(()=>commandError.value || backupIssue.value)
  const remoteIssue=ref('')
  const incoming=ref('')
  const conflict=ref(false)
  const history=shallowRef<string[]>([])
  const uncertain=ref<'apply'|'join'>()
  const unverified=computed(()=>!!uncertain.value)
  const changed=ref(false)
  const confirmed=ref(false)
  const running=computed(()=>action.value ? actions[action.value] : '')
  // Git transfer runs alongside ordinary edits. Only a local hand-off needs
  // exclusive access to the editor. The Rust core checks the actual baseline.
  const locked=computed(()=>unverified.value || ['apply','join','restore','recover'].includes(action.value || ''))
  const badge=computed(()=>{
    if (running.value) return running.value
    if (unverified.value || status.value?.pending) return '待核对'
    if (conflict.value) return '有分歧'
    if (incoming.value) return '待接收'
    if (remoteIssue.value || commandError.value) return '请检查'
    if (backupIssue.value) return confirmed.value && !changed.value ? '已同步 · 备份失败' : '备份失败'
    if (!status.value?.enabled) return ''
    if (changed.value || !status.value.base) return '待同步'
    return confirmed.value?'已同步':'尚未核对'
  })

  let idle:number|undefined
  let periodic:number|undefined
  let edits=0
  let closing=false
  let network:Promise<Reply>|undefined

  function schedule() {
    window.clearTimeout(idle)
    if (closing || conflict.value || !status.value?.enabled) return
    idle=window.setTimeout(()=>{
      if (!status.value?.enabled) return
      if (host.paused() || action.value) schedule()
      else void run({action:'sync'})
    },20_000)
  }

  function committed() {
    edits++
    changed.value=true
    schedule()
  }

  function stop() {
    window.clearTimeout(idle)
    window.clearInterval(periodic)
  }

  function reset() {
    stop()
    status.value=undefined
    uncertain.value=undefined
    conflict.value=changed.value=confirmed.value=false
    incoming.value=remoteIssue.value=message.value=commandError.value=backupIssue.value=''
    history.value=[]
  }

  async function attach() {
    const library=host.current()
    reset()
    await run({action:'status'})
    if (host.current()!==library || closing) return
    periodic=window.setInterval(()=>{
      if (status.value?.automatic && !host.paused()) void run({action:'autoBackup'})
    },30*60_000)
    if (status.value?.automatic) await run({action:'autoBackup'})
    if (host.current()!==library || closing) return
    if (status.value?.enabled) await run({action:'sync'})
    else if (status.value?.pending) remoteIssue.value='请先核对上次推送的结果。'
  }

  async function receive() {
    const commit=incoming.value, library=host.current()
    if (!commit || !library || action.value || closing || unverified.value) return
    const blocked=host.blocked()
    if (blocked) {
      remoteIssue.value=blocked
      return
    }
    action.value='apply'
    try {
      const draft=await host.draft(library)
      if (draft) {
        remoteIssue.value=draft
        return
      }
    } catch {
      remoteIssue.value='无法核实本机草稿，未接收远端变更。'
      return
    } finally {action.value=undefined}
    // The active tab, open dialogs and pending operations may have changed
    // while IndexedDB was reading draft keys. Never import through a stale UI.
    remoteIssue.value=host.blocked()
    if (remoteIssue.value || host.current()!==library || incoming.value!==commit) return
    await run({action:'apply',commit})
  }

  async function recheck() {
    const library=host.current()
    const handoff=uncertain.value
    if (action.value || !handoff) return
    action.value=handoff
    let joined=false
    try {
      const selected=await invoke<Library|null>('current_library')
      if (handoff==='join') {
        // A join always creates a fresh local identity. Its result can be
        // discovered without downloading another copy or losing the old draft.
        if ((selected?.id ?? null)!==library) {
          if (!selected) throw new Error('无法确认接入结果。')
          await host.load(selected)
          joined=true
        }
      } else {
        const reply=await invoke<Reply>('vault',{request:{action:'status',library}})
        if (!selected || selected.id!==library || !reply.status) throw new Error('未能核实当前库')
        await host.load(selected)
        status.value=reply.status
        if (reply.status.base===incoming.value) {
          message.value='已核实并接收远端变更。'
          incoming.value=remoteIssue.value=commandError.value=backupIssue.value=''
          confirmed.value=true
          // Read the merged visit totals on the next pass, never repeat apply.
          changed.value=true
          schedule()
        } else {
          incoming.value=''
          remoteIssue.value='未确认接收，请重新检查远端。'
        }
      }
      uncertain.value=undefined
    } catch (cause) {
      commandError.value='知识库状态待核，已暂停编辑。'+explain(cause)
    } finally {action.value=undefined}
    if (joined) await attach()
  }

  async function run(command:Command):Promise<void> {
    if (closing || action.value || unverified.value) return
    const start=edits
    const library=host.current()
    const op=command.action
    action.value=op
    commandError.value=message.value=''
    if (op==='history' || op==='disable' || op==='connect') history.value=[]
    if (op==='sync') window.clearTimeout(idle)
    let success=false
    let sent=false
    try {
      if (op==='join') await host.beforeJoin()
      const request={...command,library}
      sent=true
      const task=invoke<Reply>('vault',{request})
      if (op==='sync') network=task
      const reply=await task
      if (host.current()!==library || closing || reply.cancelled) return
      if (reply.status) status.value=reply.status
      // A successful check can skip publication. Only a new local snapshot
      // (including one made before applying a remote update) clears the warning.
      if (reply.backedUp) backupIssue.value=''
      if (op==='disable') window.clearTimeout(idle)
      if (op==='status' && !reply.status) throw new Error('无法核实备份与同步设置。')
      if (reply.history) history.value=reply.history
      message.value=reply.message || ''
      if (op==='sync' || op==='connect' || op==='disable' || op==='apply' || op==='join') {
        if (op==='apply' || op==='join') {
          if (!reply.library || (op==='apply' && reply.library.id!==library)) throw new Error('未能确认接收结果。')
          await host.load(reply.library)
        }
        remoteIssue.value=''
        incoming.value=reply.incoming || ''
        conflict.value=!!reply.conflict
        if (reply.conflict) remoteIssue.value=reply.message || '本机与远端均有修改，已保留两份内容。'
        confirmed.value=op==='sync' || op==='apply'
        changed.value=!!reply.changed || edits!==start
        if (changed.value) schedule()
      }
      success=true
    } catch (cause) {
      if (library!==host.current() || closing) return
      if (op==='backup' || op==='autoBackup') backupIssue.value='本机备份失败：'+explain(cause)
      else commandError.value=explain(cause)
      if (op==='sync') {
        remoteIssue.value=commandError.value
        confirmed.value=false
        incoming.value=''
      }
      if (sent && (op==='apply' || op==='join')) uncertain.value=op
      if (['sync','connect','disable','automatic'].includes(op)) {
        // The response can fail after a configuration change or Git push.
        // Refresh local bookkeeping only, without resending the write.
        const state=await invoke<Reply>('vault',{request:{action:'status',library}}).catch(()=>undefined)
        if (library===host.current() && state?.status) status.value=state.status
      }
    } finally {
      action.value=undefined
      network=undefined
    }
    if (unverified.value) return recheck()
    if (!success || closing) return
    if (op==='join') return attach()
    if (op==='connect') return run({action:'sync'})
    if (op==='automatic' && status.value?.automatic) return run({action:'autoBackup'})
    if (op==='sync' && incoming.value) return receive()
  }

  async function finish() {
    stop()
    if (!action.value && status.value?.enabled && !conflict.value && !incoming.value) void run({action:'sync'})
    closing=true
    if (!network) return
    // Exiting stops waiting, not the remote write. Reopening always verifies
    // the original pending commit before creating another one.
    let timeout:number|undefined
    try {
      await Promise.race([network.catch(()=>{}),new Promise<void>(resolve=>{timeout=window.setTimeout(resolve,2000)})])
    } finally {window.clearTimeout(timeout)}
  }

  return {status,message,error,commandError,backupIssue,remoteIssue,incoming,conflict,history,running,action,locked,unverified,badge,
    attach,committed,run,receive,recheck,finish,stop}
}

export type Vault=ReturnType<typeof useVault>
