import { computed, ref, shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import type { Page } from '../tree'

export type Library={id:string;name:string;pages:Page[];treeVersion:number}

// Revisions are local to a library. On import the core re-versions changed
// notes even when both devices happened to save the same revision number.
export function sameRevision(library:string|undefined,opened:Map<string,{revision:number}>,next:Library) {
  const keep=new Set<string>()
  if (library===next.id) {
    for (const page of next.pages) {
      if (opened.get(page.id)?.revision===page.revision) keep.add(page.id)
    }
  }
  return keep
}

export type Settings={
  backupMinutes:number;cleanup:boolean;keepAuto:number;keepSync:number
  upload:'manual'|'exit'|'timed';uploadMinutes:number
}
type Status=Settings & {
  repo:string;branch:string;enabled:boolean;automatic:boolean
  lastBackup:string|null;base:string|null;pending:boolean;syncUnavailable?:boolean
}
type Backup={
  id:string;time:string;kind:'manual'|'auto'|'sync'|'upgrade';bytes:number;pages:number;assets:number
}
export type Side='local'|'remote'
type Selection={mode:Side|'merge';choices:Record<string,Side>}
type Preview={
  token:string;device:string;diverged:boolean;blocked?:string
  changes:{id:string;title:string;local:string;remote:string;removed:boolean;body:boolean;conflict:boolean;result:string}[]
}
type Remote={repo:string;branch:string}
type Command=
  | {action:'status'|'check'|'sync'|'backup'|'export'|'autoBackup'|'disable'|'backups'|'folder'}
  | {action:'verify'|'restore';backupId?:string}
  | {action:'removeBackups';ids:string[]}
  | {action:'automatic';enabled:boolean}
  | ({action:'settings'} & Settings)
  | ({action:'apply'|'preview';commit:string;token:string} & Selection)
  | {action:'diff';commit:string;item:string}
  | ({action:'connect'|'join'} & Remote)
  | ({action:'history'} & Partial<Remote>)
  | ({action:'recover';commit:string} & Partial<Remote>)
type Reply={
  status?:Status;message?:string;incoming?:string;library?:Library
  history?:string[];cancelled?:boolean;conflict?:boolean;changed?:boolean;backedUp?:boolean
  backups?:Backup[];warning?:string;preview?:Preview;diff?:Record<Side,string>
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
  automatic:'保存设置',settings:'保存策略',backups:'读取备份',removeBackups:'删除备份',folder:'打开备份目录',
  disable:'停用同步',connect:'连接 GitHub',join:'接入新库',sync:'同步中',check:'检查云端',
  preview:'更新差异',diff:'读取正文',apply:'应用变更',history:'读取历史',recover:'恢复历史版本',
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
  const cleanupIssue=ref('')
  const error=computed(()=>commandError.value || backupIssue.value || cleanupIssue.value)
  const remoteIssue=ref('')
  const incoming=ref('')
  const conflict=ref(false)
  const review=shallowRef<Preview & Selection>()
  const diff=shallowRef<{id:string} & Record<Side,string>>()
  const history=shallowRef<string[]>([])
  const backups=shallowRef<Backup[]>()
  const uncertain=ref<'apply'|'join'>()
  const unverified=computed(()=>!!uncertain.value)
  const changed=ref(false)
  const confirmed=ref(false)
  const running=computed(()=>action.value ? actions[action.value] : '')
  const transferring=computed(()=>action.value==='check' || action.value==='sync')
  // Git checks run alongside ordinary edits. Only a local hand-off needs
  // exclusive access to the editor. The Rust core checks the actual baseline.
  const locked=computed(()=>unverified.value || ['apply','join','restore','recover'].includes(action.value || ''))
  const badge=computed(()=>{
    if (running.value) return running.value
    if (unverified.value || status.value?.pending) return '待核对'
    if (incoming.value) return review.value?'待确认':'待重查'
    if (conflict.value) return '有分歧'
    if (remoteIssue.value || commandError.value || status.value?.syncUnavailable) return '请检查'
    if (backupIssue.value) return confirmed.value && !changed.value ? '已同步 · 备份失败' : '备份失败'
    if (cleanupIssue.value) return '清理待检查'
    if (!status.value?.enabled) return ''
    if (changed.value || !status.value.base) return '待同步'
    return confirmed.value?'已同步':'尚未核对'
  })

  let periodic:number|undefined
  let edits=0
  let closing=false
  let inFlight:Promise<void>|undefined
  let endWait:(()=>void)|undefined

  function clearReview() {
    review.value=diff.value=undefined
  }

  function invalidate() {
    edits++
    confirmed.value=false
    // Keep the incoming head as a stop sign for automatic publication. The
    // decisions were based on different local content, so don't reuse them.
    if (incoming.value) clearReview()
  }

  function committed() {
    invalidate()
    changed.value=true
  }

  function stop() {
    window.clearInterval(periodic)
  }

  function canExchange() {
    return status.value?.enabled && !conflict.value && !incoming.value && !unverified.value && !closing
  }

  function online() {
    if (!host.paused() && canExchange()) void run({action:'check'})
  }

  // One timer serializes backup and upload when both are due. Busy ticks
  // defer work rather than dropping a whole interval.
  function schedule() {
    stop()
    const library=host.current()
    let backup=0,upload=0
    periodic=window.setInterval(async()=>{
      const s=status.value
      if (!s || host.current()!==library || closing || endWait) return
      backup++
      upload++
      if (host.paused() || action.value || unverified.value) return
      if (s.automatic && backup>=s.backupMinutes) {
        backup=0
        await run({action:'autoBackup'})
      }
      if (!endWait && host.current()===library && !host.paused() && canExchange() && s.upload==='timed' && upload>=s.uploadMinutes) {
        upload=0
        await run({action:'sync'})
      }
    },60_000)
  }

  function reset() {
    stop()
    uncertain.value=status.value=backups.value=undefined
    conflict.value=changed.value=confirmed.value=false
    incoming.value=remoteIssue.value=message.value=commandError.value=backupIssue.value=cleanupIssue.value=''
    history.value=[]
    clearReview()
  }

  async function attach() {
    const library=host.current()
    reset()
    // A library can be opened locally before a previous network request ends.
    // Wait for the shared vault command only here, not in the editor.
    if (inFlight) await inFlight
    const interrupted=()=>host.current()!==library || closing || !!endWait
    if (interrupted()) return
    await run({action:'status'})
    if (interrupted()) return
    schedule()
    if (status.value?.automatic) await run({action:'autoBackup'})
    if (interrupted()) return
    if (status.value?.enabled) await run({action:'check'})
    else if (status.value?.pending) remoteIssue.value='请先核对上次推送的结果。'
  }

  async function receive() {
    const commit=incoming.value, library=host.current(), plan=review.value
    if (!commit || !library || !plan || plan.blocked || action.value || closing || unverified.value) return
    if (plan.mode==='merge' && plan.changes.some(c=>c.conflict && !plan.choices[c.id])) return
    remoteIssue.value=host.blocked()
    if (remoteIssue.value) return
    action.value='apply'
    try {
      const draft=await host.draft(library)
      if (draft) {
        remoteIssue.value=draft
        return
      }
    } catch {
      remoteIssue.value='无法核实本机草稿，未接收云端变更。'
      return
    } finally {action.value=undefined}
    remoteIssue.value=host.blocked()
    if (remoteIssue.value || host.current()!==library || review.value!==plan || incoming.value!==commit) return
    const {token,mode,choices}=plan
    await run({action:'apply',commit,token,mode,choices})
  }

  async function recheck() {
    const library=host.current()
    const handoff=uncertain.value
    if (action.value || !handoff) return
    action.value=handoff
    let joined=false,applied=false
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
        if (!selected || selected.id!==library || !reply.status || reply.status.syncUnavailable) throw new Error('未能核实当前库')
        status.value=reply.status
        clearReview()
        if (reply.status.base===incoming.value) {
          await host.load(selected)
          applied=true
          incoming.value=remoteIssue.value=commandError.value=''
          conflict.value=confirmed.value=false
          // The accepted head is the comparison base, not proof that a local
          // merge has reached the server. Check without replaying the write.
          changed.value=true
        } else {
          remoteIssue.value='未确认应用结果，请重新检查云端。'
        }
      }
      uncertain.value=undefined
    } catch (cause) {
      commandError.value='知识库状态待核，已暂停编辑。'+explain(cause)
    } finally {action.value=undefined}
    if (joined) await attach()
    if (applied) await run({action:'check'})
  }

  function run(command:Command):Promise<void> {
    if (closing || action.value || unverified.value) return Promise.resolve()
    inFlight=execute(command)
    return inFlight
  }

  async function execute(command:Command):Promise<void> {
    const start=edits
    const library=host.current()
    const op=command.action
    const checking=op==='check' || op==='sync'
    action.value=op
    commandError.value=message.value=''
    if (op==='history' || op==='disable' || op==='connect') history.value=[]
    if (op==='backups') backups.value=undefined
    if (checking) clearReview()
    let success=false
    let sent=false
    try {
      if (op==='join') await host.beforeJoin()
      const request={...command,library}
      sent=true
      const reply=await invoke<Reply>('vault',{request})
      if (host.current()!==library || closing || reply.cancelled) return
      if (reply.status) status.value=reply.status
      // A skipped check never clears an earlier backup failure.
      if (reply.backedUp) {
        backupIssue.value=''
        backups.value=undefined
      }
      if (reply.warning || reply.backedUp || op==='removeBackups') cleanupIssue.value=reply.warning || ''
      if (op==='status' && !reply.status) throw new Error('无法核实备份与同步设置。')
      if (reply.history) history.value=reply.history
      if (reply.backups) backups.value=reply.backups
      message.value=reply.message || ''
      if (op==='preview' || op==='diff') {
        if (edits!==start || command.commit!==incoming.value || !review.value) return
        if (command.action==='diff') {
          if (!reply.diff) throw new Error('无法读取对照正文。')
          diff.value={id:command.item,...reply.diff}
        } else {
          if (command.token!==review.value.token || !reply.preview?.token) throw new Error('差异已过期，请重新检查。')
          review.value={...reply.preview,mode:command.mode,choices:command.choices}
        }
      }
      if (checking || op==='connect' || op==='disable' || op==='apply' || op==='join') {
        if (op==='apply' || op==='join') {
          if (!reply.library || (op==='apply' && reply.library.id!==library)) throw new Error('未能确认接收结果。')
          await host.load(reply.library)
        }
        remoteIssue.value=''
        incoming.value=reply.incoming || ''
        conflict.value=!!reply.conflict
        if (reply.conflict && !reply.incoming) remoteIssue.value=reply.message || '本机与云端均有修改，已保留两份内容。'
        clearReview()
        if (reply.incoming && reply.preview?.token && edits===start) {
          review.value={...reply.preview,mode:reply.preview.diverged?'merge':'remote',choices:{}}
        }
        confirmed.value=(checking || op==='apply') && !reply.conflict && !reply.incoming && !reply.status?.pending
        changed.value=!!reply.changed || edits!==start
      }
      success=true
    } catch (cause) {
      if (library!==host.current() || closing) return
      if (op==='backup' || op==='autoBackup') backupIssue.value='本机备份失败：'+explain(cause)
      else commandError.value=explain(cause)
      if (checking) {
        remoteIssue.value=commandError.value
        confirmed.value=false
      }
      if (op==='preview') clearReview()
      if (op==='removeBackups') backups.value=undefined
      if (sent && (op==='apply' || op==='join')) uncertain.value=op
      if (checking || ['connect','disable','automatic','settings','removeBackups'].includes(op)) {
        // Refresh local bookkeeping only, without resending a write.
        const state=await invoke<Reply>('vault',{request:{action:'status',library}}).catch(()=>undefined)
        if (!closing && library===host.current() && state?.status) status.value=state.status
      }
    } finally {
      action.value=undefined
      inFlight=undefined
    }
    if (unverified.value) return recheck()
    if (!success || closing) return
    if (op==='join') return attach()
    if (op==='connect' || op==='automatic' || op==='settings' || op==='disable') schedule()
    if (op==='connect') return run({action:'sync'})
    if (op==='automatic' && status.value?.automatic) return run({action:'autoBackup'})
    if (op==='apply' && changed.value) {
      await run({action:'sync'})
      if (host.current()===library && remoteIssue.value) remoteIssue.value='本机已应用，云端未确认。'+remoteIssue.value
    }
  }

  function skipWait() {
    endWait?.()
  }

  async function finish(switching=false):Promise<'done'|'skipped'|'cancelled'> {
    let interrupted:'skipped'|'cancelled'|undefined
    async function publish() {
      const library=host.current()
      const syncing=action.value==='sync'
      const allowed=()=>!interrupted && host.current()===library && canExchange() && status.value?.upload!=='manual'
      // Local backups use the same command slot as uploads. Wait for it
      // before deciding what to send, including saves made during the backup.
      if (inFlight) await inFlight
      if (!allowed()) return
      if (!syncing && (changed.value || status.value?.pending || !confirmed.value)) {
        await run({action:'sync'})
      }
      // An in-flight upload or a replay can confirm an older frozen snapshot.
      // Send later saves once, within this same deadline, never on an unknown result.
      if (allowed() && confirmed.value && changed.value && status.value?.base && !status.value.pending) {
        await run({action:'sync'})
      }
    }
    // Leaving stops waiting, not a remote write. Reopening always verifies
    // the original pending commit before creating another one.
    const limit=new Promise<void>(resolve=>{
      endWait=()=>{
        // A timeout can skip a network wait, not kill a local backup or cleanup.
        interrupted=!switching && action.value==='autoBackup' ? 'cancelled' : 'skipped'
        resolve()
      }
    })
    const timeout=window.setTimeout(skipWait,15_000)
    try {
      await Promise.race([publish(),limit])
      if (!switching && interrupted!=='cancelled') {
        closing=true
        stop()
      }
      return interrupted ?? 'done'
    } finally {
      endWait=undefined
      window.clearTimeout(timeout)
    }
  }

  return {status,message,error,commandError,backupIssue,cleanupIssue,remoteIssue,incoming,review,diff,conflict,history,backups,
    running,transferring,action,locked,unverified,badge,attach,invalidate,committed,run,receive,recheck,finish,skipWait,online,stop}
}

export type Vault=ReturnType<typeof useVault>
