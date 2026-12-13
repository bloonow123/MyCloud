import { shallowRef } from 'vue'

type Account = { username: string; library: string; csrf: string; expiresIn: number }
export const account = shallowRef<Account>()
const events = new BroadcastChannel('mycloud-auth')
let timer: number | undefined
let identity: Pick<Account, 'username'|'library'> | undefined

function lock() {
  window.clearTimeout(timer)
  account.value = undefined
  document.title = 'MyCloud'
}
events.onmessage = lock

function accept(session: Account & { authenticated: boolean }) {
  if (!session.authenticated) return lock()
  // A server may have restarted on the same address with a different library.
  if (identity && (identity.library !== session.library || identity.username !== session.username)) {
    lock()
    throw new Error('账号或工作区已切换。请在新标签页打开新库，此页保留原来的编辑内容。')
  }
  identity = { username: session.username, library: session.library }
  account.value = session
  window.clearTimeout(timer)
  timer = window.setTimeout(lock, session.expiresIn * 1000)
}

async function status() {
  const result = await fetch('/api/session', { cache:'no-store', signal: AbortSignal.timeout(10000) })
  if (!result.ok) throw new Error('无法检查登录状态，请稍后再试。')
  return result.json()
}

export async function checkSession() {
  const previous = account.value
  const session = await status()
  if (previous === account.value) accept(session)
}

export async function login(username: string, password: string) {
  const { csrf } = await status()
  const result = await fetch('/api/login', {
    method: 'POST', headers: { 'Content-Type':'application/json', 'X-CSRF-Token':csrf },
    body: JSON.stringify({username,password}), signal: AbortSignal.timeout(15000),
  })
  const data = await result.json()
  if (!result.ok) throw new Error(data.error || '登录失败，请重试。')
  accept(data)
}

export async function authorized(path: string, options: RequestInit = {}) {
  const active = account.value
  if (!active) throw new Error('请重新登录')
  const headers = new Headers(options.headers)
  if (options.method === 'POST') headers.set('X-CSRF-Token', active.csrf)
  const result = await fetch(path, { cache:'no-store', signal:AbortSignal.timeout(10000), ...options, headers })
  if ((result.status === 401 || result.status === 403) && active.csrf === account.value?.csrf) lock()
  return result
}

export async function logout() {
  const result = await authorized('/api/logout', {method:'POST'})
  if (!result.ok) throw new Error('未能确认退出，请重试。')
  lock()
  events.postMessage('logout')
}
