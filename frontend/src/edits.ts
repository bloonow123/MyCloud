import { ChangeSet } from '@codemirror/state'

export type Edit = { from:number; to:number; insert:string }

export function editsOf(changes?: ChangeSet) {
  if (!changes) return
  const edits: Edit[] = []
  changes.iterChanges((from,to,_a,_b,insert)=>edits.push({from,to,insert:insert.toString()}))
  return edits
}

// Identical text can still move an original span: delete the first of two
// identical lines and append a copy. Only unchanged positions are a no-op.
export function shifted(changes?: ChangeSet) {
  let moved = false
  changes?.iterChangedRanges((from,to,newFrom,newTo) => {
    if (from !== newFrom || to !== newTo) moved = true
  })
  return moved
}

export function loadChanges(json:unknown, length:number) {
  if (json === undefined) return
  try {
    const changes = ChangeSet.fromJSON(json)
    if (changes.newLength === length) return changes
  } catch {
    // A legacy or damaged trace must not prevent recovering the text itself.
  }
}
