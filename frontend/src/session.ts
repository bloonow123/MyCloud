import { shallowReactive } from 'vue'
import { ChangeSet, type Text } from '@codemirror/state'
import { account, authorized } from './access'

export type Asset = { name: string; data: string }
type Note = { id: string; library: string; revision: number; text: string }
type Edit = { from:number; to:number; insert:string }
type Submission = { library: string; base: number; text: string; requestId: string; assets: Asset[];
  edits?: Edit[]; confirmation?: string }
type Pending = { sequence: number; body: Submission; digest: string }
type Draft = { text: string; assets: Asset[]; revision: number; sequence: number; pending?: Pending;
  changes?: unknown; tail?: unknown }
export type Backlink = { point?:boolean; home?:boolean; evidenceCount?:number; id:string; title:string; revision:number; line:number; embed:boolean; anchor:string|null }

function editsOf(changes?: ChangeSet) {
  if (!changes) return
  const edits: Edit[] = []
  changes.iterChanges((from,to,_a,_b,insert)=>edits.push({from,to,insert:insert.toString()}))
  return edits
}

// Identical text can still move an original span: delete the first of two
// identical lines and append a copy. Only unchanged positions are a no-op.
function shifted(changes?: ChangeSet) {
  let moved = false
  changes?.iterChangedRanges((from,to,newFrom,newTo) => {
    if (from !== newFrom || to !== newTo) moved = true
  })
  return moved
}

function loadChanges(json:unknown, length:number) {
  if (json === undefined) return
  try {
    const changes = ChangeSet.fromJSON(json)
    if (changes.newLength === length) return changes
  } catch {
    // A legacy or damaged trace must not prevent recovering the text itself.
  }
}

export type Session = {
  id: string
  text: string
  serverText: string
  draftText: string
  assets: Asset[]
  revision: number
  status: 'clean' | 'dirty' | 'saving' | 'unknown' | 'conflict' | 'recovery'
  message: string
  draftSaved: boolean
  unresolved: boolean
  retry: boolean
  impact?: {token:string; items:Backlink[]}
  edit(doc: Text, changes: ChangeSet, asset?: Asset): void
  flush(): Promise<void>
  dispose(): void
  save(confirmation?: string): Promise<void>
  restore(): void
  discard(): Promise<void>
}

// Resolve only on transaction commit. A successful put can still be rolled back.
function transaction<T>(db: IDBDatabase, mode: IDBTransactionMode,
                        run: (store: IDBObjectStore) => Pick<IDBRequest<T>, 'result'>): Promise<T> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction('drafts', mode)
    const request = run(tx.objectStore('drafts'))
    tx.oncomplete = () => resolve(request.result)
    tx.onabort = () => reject(tx.error)
  })
}

// One draft per editing session. Another tab can read the same server note but
// cannot take this slot until its tab closes or the document reloads.
function claim(key: string): Promise<(() => void) | null> {
  return new Promise((resolve, reject) => {
    navigator.locks.request(key, { ifAvailable: true }, lock => {
      if (!lock) return resolve(null)
      return new Promise<void>(release => resolve(release))
    }).catch(reject)
  })
}

async function openSlot(note: Note) {
  const db = await new Promise<IDBDatabase>((resolve, reject) => {
    const request = indexedDB.open('mycloud', 1)
    request.onupgradeneeded = () => request.result.createObjectStore('drafts')
    request.onsuccess = () => resolve(request.result)
    request.onerror = () => reject(request.error)
  })
  const scope = JSON.stringify([note.library, account.value!.username, note.id]) + ':'
  const range = IDBKeyRange.bound(scope, scope + '\uffff')
  const existing = await transaction(db, 'readonly', store => store.getAllKeys(range))
  const preferred = sessionStorage.getItem(scope)
  if (preferred && existing.includes(preferred)) existing.unshift(preferred)
  const keys = new Set([...existing, scope + crypto.randomUUID()])
  for (const key of keys) {
    if (typeof key !== 'string' || !key.startsWith(scope)) continue
    const release = await claim(key)
    if (!release) continue
    try {
      sessionStorage.setItem(scope, key)
      const draft: Draft | undefined = await transaction(db, 'readonly', store => store.get(key))
      return {
        draft,
        dispose() { db.close(); release() },
        write: (data?: Draft) => transaction(db, 'readwrite',
          store => data ? store.put(data, key) : store.delete(key)),
      }
    } catch (e) {
      db.close()
      release()
      throw e
    }
  }
  db.close()
  throw new Error('无法取得独立草稿')
}

async function readNote(id: string): Promise<Note> {
  const result = await authorized('/api/notes/' + encodeURIComponent(id),
    { cache: 'no-store', signal: AbortSignal.timeout(10000) })
  const note = await result.json()
  if (!result.ok) throw new Error(note.error || '无法读取笔记')
  if (note.id !== id || typeof note.text !== 'string' || !Number.isSafeInteger(note.revision)
      || note.library !== account.value?.library) throw new Error('笔记版本或工作区无效')
  note.text = note.text.replace(/\r\n?/g,'\n')
  return note
}

async function receipt(response: Response, id: string, body: Submission) {
  if (!response.ok) throw new Error('保存结果待核')
  const saved = await response.json()
  if (saved.id !== id || saved.library !== body.library || saved.requestId !== body.requestId
      || saved.revision !== body.base + 1) throw new Error('凭据不匹配')
  return body.base + 1
}

async function digest(id: string, sequence: number, body: Submission) {
  const data = new TextEncoder().encode(JSON.stringify([id, sequence, body]))
  const hash = await crypto.subtle.digest('SHA-256', data)
  return btoa(String.fromCharCode(...new Uint8Array(hash)))
}

class DamagedSubmission extends Error {}

async function lookup(id: string, pending: Pending) {
  const { body, sequence } = pending
  if (pending.digest !== await digest(id, sequence, body)) throw new DamagedSubmission()
  return authorized('/api/operations/' + encodeURIComponent(body.requestId))
}

const storageWarning = '本机草稿不可用，未保存的输入仅在当前页。请勿刷新，必要时先复制或导出。'

export async function openSession(id: string, published: () => void): Promise<Session> {
  const note = await readNote(id)
  const slot = await openSlot(note).catch(() => null)
  let recovery = slot?.draft
  if (slot) slot.draft = undefined
  let sequence = 0
  let pending: Pending | undefined
  // One compact edit map against the last acknowledged text. While a save is
  // pending, also track edits relative to the frozen request in case it succeeds.
  let changes: ChangeSet | undefined = ChangeSet.empty(note.text.length)
  let tail: ChangeSet | undefined
  let timer: number | undefined

  const s = shallowReactive<Session>({
    id, text: note.text, serverText: note.text, revision: note.revision, assets: [],
    status: 'clean', message: slot ? '' : storageWarning, draftSaved: false, draftText: '',
    unresolved: false, retry: false, edit, flush, save, restore, discard,
    dispose() {
      window.clearTimeout(timer)
      slot?.dispose()
    },
  })

  // A previous window may have closed between publication and the response.
  // Confirm its exact request before offering a draft; never infer from text.
  if (slot && recovery?.pending) {
    const { body, sequence: sent } = recovery.pending
    try {
      const result = await lookup(id, recovery.pending)
      if (result.status === 404) s.retry = true
      else {
        const revision = await receipt(result, id, body)
        if (revision > note.revision) {
          note.revision = s.revision = revision
          note.text = s.text = s.serverText = body.text
        }
        if (sent === recovery.sequence && recovery.text === body.text) recovery = undefined
        else {
          recovery.revision = revision
          recovery.changes = recovery.tail
          recovery.tail = undefined
          recovery.pending = undefined
        }
        changes = ChangeSet.empty(note.text.length)
        queueMicrotask(published)
        await slot.write(recovery)
      }
    } catch {
      s.message = recovery?.pending ? '上次保存尚未核实，请先恢复草稿。' : storageWarning
    }
  }
  if (recovery) {
    s.status = 'recovery'
    s.draftText = recovery.text
    s.unresolved = !!recovery.pending
  }
  return s

  function restore() {
    if (!recovery) return
    s.text = recovery.text
    s.assets = recovery.assets
    sequence = recovery.sequence
    pending = recovery.pending
    changes = loadChanges(recovery.changes, s.text.length)
    tail = loadChanges(recovery.tail, s.text.length)
    s.revision = recovery.revision
    s.status = pending ? 'unknown' : note.revision === s.revision ? 'dirty' : 'conflict'
    s.message = pending ? (s.retry ? '未查到凭据，重试只发送上次保存的内容。' : '请核对上次保存结果。')
      : s.status === 'conflict' ? '草稿基于旧版本，请与服务端正文对照。' : ''
    s.draftSaved = true
    s.draftText = ''
    recovery = undefined
  }

  function edit(doc: Text, delta: ChangeSet, asset?: Asset) {
    if (recovery) return
    const text = doc.toString()
    changes = changes?.compose(delta)
    tail = tail?.compose(delta)
    if (s.impact) {
      s.impact = undefined
      s.message = slot ? '' : storageWarning
    }
    s.text = text
    if (asset && !s.assets.some(item => item.name === asset.name)) s.assets = [...s.assets, asset]
    sequence++
    if (s.status === 'clean' || s.status === 'dirty') {
      s.status = text === s.serverText && !shifted(changes) ? 'clean' : 'dirty'
      if (s.status === 'clean') changes = ChangeSet.empty(text.length)
    }
    s.draftSaved = false
    // Throttle rather than debounce: continuous typing must also be recoverable.
    timer ??= window.setTimeout(flush, 250)
  }

  async function flush() {
    window.clearTimeout(timer)
    timer = undefined
    if (recovery || !slot) return
    const snapshot = s.status === 'clean' ? undefined
      : { text: s.text, assets: s.assets, revision: s.revision, sequence, pending,
          changes: changes?.toJSON(), tail: tail?.toJSON() }
    try {
      await slot.write(snapshot)
      if (!snapshot || (sequence === snapshot.sequence && pending === snapshot.pending)) {
        s.draftSaved = !!snapshot
      }
      if (s.message === storageWarning) s.message = ''
    } catch {
      s.draftSaved = false
      s.message = storageWarning
    }
  }

  async function discard() {
    if (pending || s.unresolved || s.status === 'saving') return
    const before = sequence
    try {
      const latest = await readNote(id)
      if (sequence !== before || pending) return
      if (latest.library !== note.library) throw new Error()
      recovery = undefined
      sequence++
      s.status = 'clean'
      s.text = s.serverText = latest.text
      changes = ChangeSet.empty(latest.text.length)
      tail = undefined
      s.impact = undefined
      s.revision = latest.revision
      s.assets = []
      s.draftText = ''
      s.message = slot ? '' : storageWarning
      await flush()
    } catch {
      s.message = '无法重新载入同一工作区，已保留本机内容。'
    }
  }

  async function save(confirmation?:string) {
    if (s.status !== 'dirty' && s.status !== 'unknown') return
    if (confirmation && s.impact?.token !== confirmation) return
    s.impact = undefined
    const checking = !!pending
    const retry = s.retry
    s.retry = false
    s.status = 'saving'
    s.message = slot ? '' : storageWarning
    if (!pending) {
      const sent = sequence
      tail = ChangeSet.empty(s.text.length)
      const body = { library: note.library, base: s.revision, requestId: crypto.randomUUID(),
        edits:editsOf(changes), confirmation,
        text: s.text, assets: s.assets.filter(a => s.text.includes('assets/' + a.name)) }
      try {
        pending = { sequence:sent, body, digest:await digest(id, sent, body) }
      } catch {
        tail = undefined
        s.status = 'dirty'
        s.message = '无法生成保存摘要，未发送请求。请先导出正文。'
        return
      }
    }
    s.unresolved = true
    const { body, sequence: sent } = pending
    await flush()
    try {
      // A retry sends the frozen request, never edits typed while it was in flight.
      let result = checking ? await lookup(id, pending) : null
      if (result?.status === 404 && !retry) {
        s.retry = true
        s.status = 'unknown'
        s.message = '未查到凭据。重试只会发送原保存内容，之后的修改仍需另存。'
        return
      }
      if (!result || result.status === 404) {
        result = await authorized('/api/notes/' + encodeURIComponent(id), {
          method: 'POST', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(body), signal: AbortSignal.timeout(30000),
        })
        // Refusing a retry is not proof that the first attempt was rejected.
        if (checking && (result.status === 401 || result.status === 403)) throw new Error('原保存结果待核')
        if (result.status >= 400 && result.status < 500) {
          const error = await result.json()
          let reason = error.error || '保存未受理。'
          if (result.status === 409) {
            const latest = await readNote(id).catch(() => null)
            if (latest?.library === note.library) s.serverText = latest.text
            else reason += ' 无法取得新版本，当前仅能对照原始基线。'
          }
          if (result.status === 412 && error.impact && sent === sequence) s.impact = error.impact
          s.message = reason
          s.status = result.status === 409 ? 'conflict' : 'dirty'
          pending = undefined
          tail = undefined
          s.unresolved = false
          return
        }
      }
      s.revision = await receipt(result, id, body)
      s.serverText = body.text
      changes = sent === sequence ? ChangeSet.empty(body.text.length) : tail
      tail = undefined
      s.assets = s.assets.filter(a => !body.assets.some(saved => saved.name === a.name))
      s.status = sent === sequence ? 'clean' : 'dirty'
      pending = undefined
      s.unresolved = false
      queueMicrotask(published)
    } catch (e) {
      s.status = 'unknown'
      s.message = e instanceof DamagedSubmission
        ? '本机保存记录校验失败，已停止重试。请先导出正文。'
        : '未收到有效保存凭据，请重新核对。'
    } finally {
      if (!slot) s.message = storageWarning
      await flush()
    }
  }
}
