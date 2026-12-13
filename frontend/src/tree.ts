import { computed, ref, shallowRef } from 'vue'
import { account, authorized } from './access'

export type Page = {
  id: string
  title: string
  parent: string | null
  position: number
  revision: number
}
export type Change =
  | { action: 'create'; parent: string | null; title: string }
  | { action: 'rename'; id: string; title: string }
  | { action: 'move'; id: string; parent: string | null; before: string | null }
  | { action: 'delete'; id: string; revision: number; token: string; parent: string | null }
  | { action: 'restore'; id: string; title: string; parent: string | null }
  | { action: 'extract'; id: string; revision: number; start: number; title: string; token: string }

type Command = Change & { requestId: string; library: string; base: number }
type Pending = { command: Command; digest: string }
type Snapshot = { library: string; treeVersion: number; notes: Page[] }

async function checksum(command: Command) {
  const bytes = new TextEncoder().encode(JSON.stringify(command))
  const hash = await crypto.subtle.digest('SHA-256', bytes)
  return btoa(String.fromCharCode(...new Uint8Array(hash)))
}

export function usePageTree() {
  const { library, username } = account.value!
  const scope = 'mycloud:tree:' + JSON.stringify([library, username]) + ':'
  const notes = shallowRef<Page[]>([])
  const byId = computed(() => new Map(notes.value.map(n => [n.id, n])))
  const version = ref(0)
  const busy = ref(false)
  const pending = shallowRef<Pending>()
  const onlyInMemory = ref(false)
  const retry = ref(false)
  const warning = ref('')

  function path(id: string | null) {
    const result: Page[] = []
    for (let page = id && byId.value.get(id); page; page = page.parent && byId.value.get(page.parent)) {
      result.push(page)
    }
    return result.reverse()
  }

  async function refresh() {
    const response = await authorized('/api/notes')
    if (!response.ok) throw new Error('无法读取页面树。')
    const data: Snapshot = await response.json()
    if (data.library !== library || !Number.isSafeInteger(data.treeVersion) || !Array.isArray(data.notes)) {
      throw new Error('页面树与当前工作区不一致。')
    }
    if (data.treeVersion < version.value) return
    notes.value = data.notes
    version.value = data.treeVersion
  }

  // Store only small, unconfirmed operations. Separate keys prevent one tab
  // overwriting another tab's outstanding creation on the same tree version.
  function recover() {
    retry.value = false
    try {
      const key = Object.keys(localStorage).find(key => key.startsWith(scope))
      if (!key) return
      const record = JSON.parse(localStorage.getItem(key)!) as Pending
      if (record.command.library !== library || scope + record.command.requestId !== key) throw new Error()
      pending.value = record
    } catch {
      warning.value = '无法读取本机操作记录。请先刷新页面树，核对上次变更。'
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
      warning.value = '本机操作记录不可用，请以刷新后的页面树为准。'
    }
  }

  async function submit(change?: Change, base = version.value) {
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
          response = await authorized('/api/tree', {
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
      if (data?.requestId !== command.requestId || data.library !== library || data.action !== command.action
          || data.treeVersion !== command.base + 1 || typeof data.id !== 'string'
          || (command.action !== 'create' && command.action !== 'extract' && data.id !== command.id)) return
      try {
        await refresh()
      } catch {
        warning.value = '变更已确认，暂时无法读取新页面树。'
        return
      }
      // A deletion removes the result from the live tree. A later operation
      // may also remove a created page before its receipt is recovered.
      if (version.value < data.treeVersion) return
      finish(command)
      return { command, id: data.id as string }
    } finally {
      busy.value = false
    }
  }

  return { notes, byId, path, version, refresh, busy, pending, onlyInMemory, warning, retry, submit }
}

export type PageTreeState = ReturnType<typeof usePageTree>
