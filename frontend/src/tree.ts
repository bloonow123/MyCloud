export type Page = {
  id: string
  title: string
  parent: string | null
  position: number
  revision: number
  island?: boolean
}
export type Change =
  | { action: 'create'; parent: string | null; title: string }
  | { action: 'rename'; id: string; title: string }
  | { action: 'move'; id: string; parent: string | null; before: string | null }
  | { action: 'delete'; id: string; revision: number; token: string; parent: string | null }
  | { action: 'restore'; id: string; title: string; parent: string | null }
  | { action: 'extract'; id: string; revision: number; start: number; title: string; token: string }
  | { action: 'purge'; id: string; revision: number; token: string }
  | { action: 'island'; id: string; pinned: boolean }

export type PageTreeState = ReturnType<typeof import('./desktop/tree').useDesktopTree>
