import test, { after, before } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { join, dirname } from 'node:path'
import { tmpdir } from 'node:os'
import { createInterface } from 'node:readline'
import { chromium } from 'playwright-core'

const channel = process.env.MYCLOUD_BROWSER || 'msedge'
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
  browser = await chromium.launch({channel, headless: true})
  console.log(channel, browser.version())
})
after(async () => browser?.close())

async function setup(t, id = 'scratch', { beforeLoad, samples = true } = {}) {
  const root = await mkdtemp(join(tmpdir(), 'mycloud-web-test-'))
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
  execFileSync(python, ['-B','-m','backend','init','--workspace',root,...(samples ? ['--samples'] : []),
    '--username','reader','--password-stdin'], {...options, input:password+'\n'})
  async function serve(port) {
    server = spawn(python, ['-B','-m','backend','serve','--port',port,'--workspace',root],
      {...options,stdio:['ignore','pipe','inherit']})
    closed = once(server,'close')
    const lines = createInterface({input:server.stdout})
    return (await lines[Symbol.asyncIterator]().next()).value
  }
  const url = await serve('0')
  assert.match(url || '',/^http:\/\/127\.0\.0\.1:\d+\/$/)
  async function restart() {
    server.kill()
    await closed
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
  return {p, open, saved, root:join(root,'notes'), login, restart}
}

const content = p => p.locator('.cm-editor:visible .cm-content')
const status = (p, name) => p.locator('footer .status.' + name).waitFor()
const button = (p, name) => p.getByRole('button', {name,exact:true})
const draft = p => p.getByText('未保存 · 本机草稿已更新').waitFor()

async function type(p, text) {
  await content(p).press('Control+End')
  await p.keyboard.insertText(text)
}

test('live widgets, navigation, source and long document preserve original bytes',async t=>{
  const {p,root,saved} = await setup(t,'precision')
  const original = await saved()
  await p.locator('.mc-image img').waitFor()
  await p.locator('.mc-displaymath .katex').waitFor()
  await p.locator('.mc-table td').first().click()
  assert.match(await content(p).innerText(), /[|] 十进制整数 /)
  await p.locator('.mc-displaymath').click()
  assert.match(await content(p).innerText(), /\\Delta = /)
  await p.locator('.mc-table').waitFor()
  const position = await p.locator('footer').innerText()
  await p.locator('nav button').last().click()
  await p.locator('nav .active').filter({hasText:'长文'}).waitFor()
  assert.equal(await content(p).count(), 1)
  const long = await readFile(join(root,'long.md'),'utf8')
  await content(p).press('Control+End')
  await p.locator('footer').filter({hasText:'行 '+long.split('\n').length+'，'}).waitFor()
  await button(p,'源码').click()
  await button(p,'即时渲染').click()
  await type(p,'只有最后一行改变。')
  await p.keyboard.press('Control+s')
  await status(p,'clean')
  assert.equal(await readFile(join(root,'long.md'),'utf8'), long+'只有最后一行改变。')
  await p.locator('nav button').first().click()
  await p.locator('nav .active').filter({hasText:'有效精度'}).waitFor()
  assert.equal(await p.locator('footer').innerText(),position)
  assert.deepEqual(await saved(), original)
})

test('Chinese composition events, undo, redo, manual save and reload',async t=>{
  const {p,saved}=await setup(t)
  const cdp=await p.context().newCDPSession(p)
  await content(p).click()
  for(const text of ['you','youxiao','有效']) {
    await cdp.send('Input.imeSetComposition',{text,selectionStart:text.length,selectionEnd:text.length})
  }
  await cdp.send('Input.insertText',{text:'有效精度'})
  await draft(p)
  assert.equal((await saved()).text,'')
  assert.equal(await content(p).innerText(),'有效精度')
  await p.keyboard.press('Control+z')
  await status(p,'clean')
  await p.keyboard.press('Control+Shift+z')
  await draft(p)
  await p.keyboard.press('Control+s')
  await status(p,'clean')
  await p.reload()
  await status(p,'clean')
  assert.equal(await content(p).innerText(),'有效精度')
})

test('formatting starts after the marker; changing mode must not comment out the line',async t=>{
  const {p,saved}=await setup(t)
  await button(p,'一级标题').click()
  await p.keyboard.insertText('标题')
  await p.keyboard.press('Enter')
  await p.keyboard.press('Enter')
  await button(p,'列表').click()
  await p.keyboard.insertText('列表项')
  await p.keyboard.press('Control+/')
  await p.locator('.cm-editor.raw').waitFor()
  await p.keyboard.press('Control+/')
  await p.locator('.cm-live').waitFor()
  await p.keyboard.press('Control+s')
  await status(p,'clean')
  assert.equal((await saved()).text,'# 标题\n\n- 列表项')
})

test('pasted image survives a draft reload, is only published on save',async t=>{
  const {p,saved,root}=await setup(t)
  const image='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+yD9sAAAAASUVORK5CYII='
  await content(p).evaluate((el,base64)=>{
    const data=new DataTransfer()
    data.items.add(new File([Uint8Array.from(atob(base64), c=>c.charCodeAt(0))],'图.png',{type:'image/png'}))
    el.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  },image)
  await draft(p)
  await p.locator('.mc-image img').waitFor()
  assert.equal((await saved()).text,'')
  await p.reload()
  await button(p,'恢复草稿').click()
  await p.locator('.mc-image img').waitFor()
  await button(p,'保存').click()
  await status(p,'clean')
  const path=(await saved()).text.match(/assets\/[0-9a-f]{64}\.png/)[0]
  assert.deepEqual(await readFile(join(root,path)),Buffer.from(image,'base64'))
  await p.reload()
  await p.waitForFunction(()=>document.querySelector('.mc-image img')?.naturalWidth===1)
})

test('response lost after commit + newer edit + another device: restore without overwrite',async t=>{
  const {p,open,saved}=await setup(t)
  await type(p,'公司电脑')
  await p.route('**/api/notes/scratch',async route=>{
    const ack = await route.fetch()
    assert.equal(ack.status(),200)
    await route.abort()
  },{times:1})
  await p.keyboard.press('Control+s')
  await status(p,'unknown')
  await type(p,'的新输入')
  const home=await open()
  assert.equal(await content(home).innerText(),'公司电脑')
  await type(home,'之外')
  await button(home,'保存').click()
  await status(home,'clean')
  await p.reload()
  await button(p,'恢复草稿').click()
  await status(p,'conflict')
  assert.equal(await content(p).innerText(),'公司电脑的新输入')
  await p.keyboard.press('Control+s')
  await p.locator('.versions').waitFor()
  assert.equal(await p.locator('.versions pre').last().innerText(),'公司电脑之外')
  assert.equal((await saved()).revision,3)
  await button(p,'载入服务端版本').click()
  await button(p,'确认放弃').click()
  await status(p,'clean')
  assert.equal(await content(p).innerText(),'公司电脑之外')
})

test('unreceived save retries the identical payload only; late success keeps newer input',async t=>{
  const {p,saved}=await setup(t)
  const payloads=[]
  await p.route('**/api/notes/scratch',async route=>{
    payloads.push(route.request().postData())
    if(payloads.length===1) return route.abort()
    const response = await route.fetch()
    await new Promise(r=>setTimeout(r,250))
    await route.fulfill({response})
  },{times:2})
  await type(p,'原稿')
  await button(p,'保存').click()
  await button(p,'核对结果').click()
  await button(p,'重试原保存').click()
  await status(p,'saving')
  await type(p,'补充')
  await draft(p)
  assert.equal(payloads[0],payloads[1])
  assert.equal((await saved()).text,'原稿')
  assert.equal(await content(p).innerText(),'原稿补充')
  await button(p,'保存').click()
  await status(p,'clean')
  assert.equal((await saved()).text,'原稿补充')
})

test('independent draft slots and server conflict in two tabs',async t=>{
  const {p,open,saved}=await setup(t)
  await type(p,'第一份')
  await draft(p)
  const other=await open(p.context())
  await status(other,'clean')
  await type(other,'第二份')
  await draft(other)
  await p.reload()
  await button(p,'恢复草稿').click()
  assert.equal(await content(p).innerText(),'第一份')
  await button(other,'保存').click()
  await status(other,'clean')
  await button(p,'保存').click()
  await status(p,'conflict')
  assert.equal((await saved()).text,'第二份')
  assert.equal(await content(p).innerText(),'第一份')
})

test('a damaged pending request cannot be silently retried or cleared',async t=>{
  const {p,saved}=await setup(t)
  await type(p,'未发送的内容')
  await p.route('**/api/notes/scratch',route=>route.abort(),{times:1})
  await button(p,'保存').click()
  await status(p,'unknown')
  const url = p.url()
  const next = await p.context().newPage()
  // Close the editor before damaging the persisted copy so pagehide cannot repair it.
  await p.close()
  await next.goto(new URL('/static/cloud.svg',url).href)
  await next.evaluate(async () => {
    const db = await new Promise((resolve,reject)=>{
      const open = indexedDB.open('mycloud')
      open.onsuccess = ()=>resolve(open.result)
      open.onerror = ()=>reject(open.error)
    })
    await new Promise((resolve,reject)=>{
      const tx = db.transaction('drafts','readwrite')
      const request = tx.objectStore('drafts').openCursor()
      request.onsuccess = ()=>{
        const cursor = request.result
        const draft = cursor.value
        draft.pending.body.text='损坏的请求'
        cursor.update(draft)
      }
      tx.oncomplete = resolve
      tx.onabort = ()=>reject(tx.error)
    })
    db.close()
  })
  await next.goto(url)
  await button(next,'恢复草稿').click()
  await button(next,'核对结果').click()
  await next.getByText(/本机保存记录校验失败/).waitFor()
  assert.equal(await content(next).innerText(),'未发送的内容')
  assert.equal((await saved()).text,'')
})

test('expired session and unavailable draft storage preserve input until manual resave',async t=>{
  const {p,saved,login}=await setup(t,'scratch',{
    beforeLoad:()=>Object.defineProperty(window,'indexedDB',{value:null}),
  })
  await p.locator('.notice').filter({hasText:'仅在当前页'}).waitFor()
  await type(p,'保留输入')
  await p.context().clearCookies()
  const response = p.waitForResponse(r=>r.status()===401)
  await button(p,'保存').click()
  await response
  await login(p)
  await status(p,'dirty')
  assert.equal(await content(p).innerText(),'保留输入')
  assert.equal((await saved()).text,'')
  await button(p,'保存').click()
  await status(p,'clean')
  assert.equal((await saved()).text,'保留输入')
})

test('logout hides the workspace, blocks private data, then allows re-login',async t=>{
  const {p,login,open}=await setup(t,'precision')
  const other=await open(p.context())
  await type(other,'另一标签的草稿')
  await draft(other)
  await button(other,'快捷键').click()
  const reloaded = p.waitForResponse(r=>r.request().isNavigationRequest())
  await button(p,'退出登录').click()
  await reloaded
  await p.locator('input[name=username]').waitFor()
  await other.locator('input[name=username]').waitFor()
  assert.equal(await other.locator('.workspace, dialog').count(),0)
  assert.equal(await other.title(),'MyCloud')
  assert.equal(await content(p).count(),0)
  assert.equal((await p.request.get(new URL('/api/notes',p.url()).href)).status(),401)
  await login(p)
  await p.locator('.mc-displaymath .katex').waitFor()
})

test('empty library: save, restart the process, reauthenticate and read the same revision',async t=>{
  const {p,saved,login,restart}=await setup(t,'scratch',{samples:false})
  assert.equal(await p.locator('nav button').count(),1)
  await type(p,'第一次保存')
  await button(p,'保存').click()
  await status(p,'clean')
  const before=await saved()
  await restart()
  assert.equal((await p.request.get(new URL('/api/notes',p.url()).href)).status(),401)
  await p.reload()
  await login(p)
  assert.equal(await content(p).innerText(),'第一次保存')
  assert.deepEqual(await saved(),before)
})
