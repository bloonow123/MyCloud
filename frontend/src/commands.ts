import { ref, shallowRef, type Ref } from 'vue'
import { account, authorized } from './access'

async function checksum(command: object) {
  const bytes = new TextEncoder().encode(JSON.stringify(command))
  const hash = await crypto.subtle.digest('SHA-256', bytes)
  return btoa(String.fromCharCode(...new Uint8Array(hash)))
}

// A page-tree or point edit is a single versioned metadata operation.
// Keep its original payload across a reload until the receipt is established.
export function useCommands<T extends { action:string }>(
  endpoint:'tree'|'points', version:Ref<number>, refresh:()=>Promise<void>,
  resultId:(change:T)=>string|undefined,
) {
  type Command = T & { requestId:string; library:string; base:number }
  type Pending = {command:Command; digest:string}
  const {library, username} = account.value!
  const scope = 'mycloud:'+endpoint+':'+JSON.stringify([library, username])+':'
  const label = endpoint==='tree' ? '页面树' : '知识点'
  const busy = ref(false)
  const pending = shallowRef<Pending>()
  const onlyInMemory = ref(false)
  const retry = ref(false)
  const warning = ref('')

  // Don't let one tab overwrite another tab's unconfirmed request.
  function recover() {
    retry.value = false
    try {
      const key = Object.keys(localStorage).find(key => key.startsWith(scope))
      if (!key) return
      const record = JSON.parse(localStorage.getItem(key)!) as Pending
      if (record.command.library !== library || scope + record.command.requestId !== key) throw new Error()
      pending.value = record
    } catch {
      warning.value = '无法读取本机操作记录。请先刷新'+label+'，核对上次变更。'
    }
  }
  recover()

  function finish(command: Command) {
    pending.value = undefined
    onlyInMemory.value = false
    try {
      localStorage.removeItem(scope + command.requestId)
      recover()
    } catch {
      warning.value = '本机操作记录不可用，请以刷新后的'+label+'为准。'
    }
  }

  async function submit(change?: T, base = version.value) {
    if (busy.value || (change && pending.value)) return
    busy.value = true
    warning.value = ''
    const resending = retry.value
    retry.value = false
    try {
      if (change) {
        const command = { ...change, requestId: crypto.randomUUID(), library, base }
        pending.value = { command, digest: await checksum(command) }
        try {
          localStorage.setItem(scope + command.requestId, JSON.stringify(pending.value))
        } catch {
          onlyInMemory.value = true
        }
      }
      if (!pending.value) return
      const { command, digest } = pending.value
      const damaged = !change && digest !== await checksum(command)
      let response: Response
      try {
        // A missing receipt is not a rejection. Recheck even on an explicit retry.
        const lookup = change ? null : await authorized('/api/operations/' + encodeURIComponent(command.requestId))
        if (damaged && !lookup?.ok) {
          warning.value = '本机操作记录已损坏，不能重发。请重新核对服务端结果。'
          return
        }
        if (lookup?.status === 404 && !resending) {
          retry.value = true
          return
        }
        if (lookup && lookup.status !== 404) {
          if (!lookup.ok) return
          response = lookup
        } else {
          response = await authorized('/api/'+endpoint, {
            method: 'POST', headers: { 'Content-Type':'application/json' }, body: JSON.stringify(command),
          })
        }
      } catch {
        return
      }
      const data = await response.json().catch(() => null)
      if (!response.ok) {
        if (response.status >= 500 || !data?.error || (!change && [401,403].includes(response.status))) return
        finish(command)
        if (response.status === 409) await refresh()
        throw new Error(data.error)
      }
      const committed = endpoint==='tree' ? data?.treeVersion : data?.version
      const expected = resultId(command)
      if (data?.requestId !== command.requestId || data.library !== library || data.action !== command.action
          || committed !== command.base + 1 || typeof data.id !== 'string'
          || (expected!==undefined && data.id!==expected)) return
      try {
        await refresh()
      } catch {
        warning.value = '变更已确认，暂时无法读取最新'+label+'。'
        return
      }
      // A deletion removes the result from the live tree. A later operation
      // may also remove a created page before its receipt is recovered.
      if (version.value < committed) return
      finish(command)
      return { command, id: data.id as string }
    } finally {
      busy.value = false
    }
  }

  return { busy, pending, onlyInMemory, retry, warning, submit }
}
