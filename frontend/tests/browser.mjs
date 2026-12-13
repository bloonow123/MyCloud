import { after, before } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { mkdtemp, rm } from 'node:fs/promises'
import { join, dirname } from 'node:path'
import { tmpdir } from 'node:os'
import { createInterface } from 'node:readline'
import { chromium } from 'playwright-core'

// Use the standalone headless shell so desktop browsers don't register test
// tabs in the Windows task switcher. Branded browser runs are opt-in.
const channel = process.env.MYCLOUD_BROWSER || 'shell'
const repo = join(import.meta.dirname,'..','..')
const env = {...process.env, PYTHONUTF8:'1'}
const options = {cwd:repo, env, windowsHide:true}
let python = join(repo,'.venv',process.platform==='win32'?'Scripts/python.exe':'bin/python')
if (process.platform==='win32') {
  // Own the actual server, not a virtualenv launcher that leaves a child running.
  python = execFileSync(python,['-B','-c','import sys; print(sys._base_executable)'],
    {...options,encoding:'utf8'}).trim()
  env.PYTHONPATH = join(repo,'.venv','Lib','site-packages')
}
let browser
before(async () => {
  browser = await chromium.launch({channel:channel==='shell' ? undefined : channel, headless:true})
  console.log(channel, browser.version())
})
after(async () => browser?.close())

export async function setup(t, id = 'scratch', { beforeLoad, samples = true, initializer } = {}) {
  const root = await mkdtemp(join(tmpdir(), 'mycloud-web-test-'))
  let workspace = join(root,'library')
  const errors = []
  const contexts = new Set()
  let server, closed
  t.after(async () => {
    try {
      for (const context of contexts) await context.close()
    } finally {
      server?.kill()
      await closed
      if (dirname(root) === tmpdir()) await rm(root, {recursive:true})
    }
    assert.deepEqual(errors, [])
  })
  const password = randomUUID()
  const init = initializer || ['-m','backend','init',...(samples ? ['--samples'] : []),
    '--username','reader','--password-stdin','--workspace']
  execFileSync(python, ['-B',...init,workspace], {...options, input:password+'\n'})
  async function serve(port) {
    server = spawn(python, ['-B','-m','backend','serve','--port',port,'--workspace',workspace],
      {...options,stdio:['ignore','pipe','inherit']})
    closed = once(server,'close')
    const lines = createInterface({input:server.stdout})
    return (await lines[Symbol.asyncIterator]().next()).value
  }
  const url = await serve('0')
  assert.match(url || '',/^http:\/\/127\.0\.0\.1:\d+\/$/)
  async function restart({restore = false} = {}) {
    server.kill()
    await closed
    if (restore) {
      const snapshot = join(root,'snapshot')
      const cli = ['-B','-m','backend']
      execFileSync(python, [...cli,'backup','--workspace',workspace,'--snapshot',snapshot], options)
      execFileSync(python, [...cli,'verify','--snapshot',snapshot], options)
      workspace = join(root,'restored')
      execFileSync(python, [...cli,'restore','--snapshot',snapshot,'--workspace',workspace], options)
    }
    assert.equal(await serve(new URL(url).port), url)
  }
  async function login(page) {
    await page.locator('input[name=username]').fill('reader')
    await page.locator('input[name=password]').fill(password)
    await page.locator('button[type=submit]').click()
    await content(page).waitFor()
  }
  async function open(context) {
    const needsLogin = !context
    context ??= await browser.newContext()
    contexts.add(context)
    const p = await context.newPage()
    p.setDefaultTimeout(6000)
    p.on('pageerror', e => errors.push(e.message))
    p.on('dialog', dialog => dialog.accept())
    if (beforeLoad) await p.addInitScript(beforeLoad)
    await p.goto(url+'#'+id)
    if (needsLogin) await login(p)
    await content(p).waitFor()
    return p
  }
  const p = await open()
  async function saved() {
    const response = await p.request.get(url+'api/notes/'+id)
    assert.equal(response.status(),200)
    return response.json()
  }
  return {p, open, saved, get root() { return join(workspace,'notes') }, login, restart}
}

export const content = p => p.locator('.cm-editor:visible .cm-content')
export const status = (p, name) => p.locator('footer .status.' + name).waitFor()
export const button = (p, name) => p.getByRole('button', {name,exact:true})
export const draft = p => p.getByText('未保存 · 本机草稿已更新').waitFor()

export async function type(p, text) {
  await content(p).press('Control+End')
  await p.keyboard.insertText(text)
}
