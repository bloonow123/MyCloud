import { computed, ref, shallowRef } from 'vue'
import { account, authorized } from './access'
import { useCommands } from './commands'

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

type Snapshot = { library: string; treeVersion: number; notes: Page[] }

export function usePageTree() {
  const { library } = account.value!
  const notes = shallowRef<Page[]>([])
  const byId = computed(() => new Map(notes.value.map(n => [n.id, n])))
  const version = ref(0)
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

  const commands = useCommands<Change>('tree',version,refresh,
    change=>change.action==='create' || change.action==='extract' ? undefined : change.id)
  return { notes, byId, path, version, refresh, ...commands }
}

export type PageTreeState = ReturnType<typeof usePageTree>
