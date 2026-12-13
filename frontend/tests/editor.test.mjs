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
  await p.locator('nav .page-link').last().click()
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
  await p.locator('nav .page-link').first().click()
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
  assert.equal(await p.locator('nav .page-link').count(),1)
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

const pageTab = (p, name) => p.getByRole('tab',{name,exact:true})
const activeTab = (p, name) => p.getByRole('tab',{name,exact:true,selected:true}).waitFor()
const branch = (p,name) => p.locator('nav .node').filter({has:p.getByRole('button',{name,exact:true})})
const treeButton = (p,name) => branch(p,name).locator('.page-link')
const treeData = async p => (await p.request.get(new URL('/api/notes',p.url()).href)).json()

async function createPage(p,title) {
  await p.getByLabel('页面标题',{exact:true}).fill(title)
  await button(p,'创建').click()
}
async function menu(p,name,action) {
  await branch(p,name).hover()
  await button(p,'更多操作：'+name).click()
  await button(p,action).click()
}

test('page tree: create from sidebar, rename and move without publishing or replacing the parent',async t=>{
  const {p,saved}=await setup(t)
  await type(p,'原页面还没保存')
  await content(p).press('ArrowLeft')
  const cursor = await p.locator('footer').innerText()
  await branch(p,'自由书写').hover()
  await button(p,'新建子页面：自由书写').click()
  await createPage(p,'线性代数')
  await activeTab(p,'线性代数')
  await status(p,'clean')
  const id = new URL(p.url()).hash.slice(1)
  const child = (await treeData(p)).notes.find(n=>n.id===id)
  assert.equal(child.parent,'scratch')
  await type(p,'子页草稿')
  await menu(p,'线性代数','重命名')
  await p.getByLabel('页面标题',{exact:true}).fill('矩阵')
  await button(p,'确认重命名').click()
  await activeTab(p,'矩阵')
  await menu(p,'矩阵','移动到…')
  await p.getByRole('combobox').selectOption({label:'我的笔记（根层）'})
  await button(p,'移动').click()
  await p.locator('.path').waitFor({state:'hidden'})
  await menu(p,'矩阵','上移')
  await p.waitForFunction(()=>[...document.querySelectorAll('nav .page-link')].at(-2)?.innerText.includes('矩阵'))
  assert.equal(new URL(p.url()).hash.slice(1),id)
  assert.equal(await content(p).innerText(),'子页草稿')
  const moved=(await treeData(p)).notes.find(n=>n.id===id)
  assert.equal(moved.parent,null)
  assert.equal(moved.revision,child.revision)
  await pageTab(p,'自由书写').click()
  await activeTab(p,'自由书写')
  await draft(p)
  assert.equal(await content(p).innerText(),'原页面还没保存')
  assert.equal((await saved()).text,'')
  assert.equal((await p.locator('footer').innerText()).split('行 ').at(-1),cursor.split('行 ').at(-1))
  await treeButton(p,'自由书写').click()
  assert.equal(await p.getByRole('tab').count(),2)
  await p.goBack()
  await activeTab(p,'矩阵')
  await p.goForward()
  await activeTab(p,'自由书写')
})

test('creating from the editor inserts one undoable, stable Markdown link into the parent draft',async t=>{
  const {p,saved}=await setup(t)
  await type(p,'前后')
  await content(p).press('ArrowLeft')
  await button(p,'新建子页面并插入链接').click()
  await createPage(p,'中[点]')
  await activeTab(p,'中[点]')
  const id = new URL(p.url()).hash.slice(1)
  await p.locator('.path button').click()
  await activeTab(p,'自由书写')
  await draft(p)
  await button(p,'源码').click()
  assert.equal(await content(p).innerText(),'前[中\\[点\\]]('+id+'.md)后')
  assert.equal((await saved()).text,'')
  await content(p).press('Control+z')
  assert.equal(await content(p).innerText(),'前后')
  await button(p,'子页面 · 1').click()
  await p.locator('.child-pages div button').waitFor()
  await content(p).press('Control+Shift+z')
  assert.equal(await content(p).innerText(),'前[中\\[点\\]]('+id+'.md)后')
  await button(p,'即时渲染').click()
  await content(p).press('Control+End')
  await button(p,'保存').click()
  await status(p,'clean')
  await menu(p,'中[点]','重命名')
  await p.getByLabel('页面标题',{exact:true}).fill('新标题')
  await button(p,'确认重命名').click()
  await pageTab(p,'新标题').waitFor()
  await p.locator('.mc-link[data-page-id="'+id+'"]').first().click({modifiers:['Control']})
  await activeTab(p,'新标题')
  assert.equal((await saved()).text,'前[中\\[点\\]]('+id+'.md)后')
})

test('closing a tab: cancel, retain/reopen a draft, discard or save explicitly',async t=>{
  const {p,saved}=await setup(t)
  await type(p,'本机记录')
  await treeButton(p,'浮点数的有效精度').click()
  await button(p,'关闭：自由书写').click()
  await button(p,'取消').click()
  await button(p,'关闭：自由书写').click()
  await button(p,'保留本机草稿').click()
  await pageTab(p,'自由书写').waitFor({state:'hidden'})
  await p.keyboard.press('Control+k')
  await p.getByLabel('搜索页面标题、章节或正文').fill('自由')
  await p.getByLabel('搜索页面标题、章节或正文').press('Enter')
  await button(p,'恢复草稿').click()
  assert.equal(await content(p).innerText(),'本机记录')
  assert.equal((await saved()).text,'')
  await button(p,'关闭：自由书写').click()
  await button(p,'放弃修改').click()
  await activeTab(p,'浮点数的有效精度')
  await treeButton(p,'自由书写').click()
  await activeTab(p,'自由书写')
  await status(p,'clean')
  await type(p,'确认发布')
  await button(p,'关闭：自由书写').click()
  await button(p,'保存并关闭').click()
  await activeTab(p,'浮点数的有效精度')
  assert.equal((await saved()).text,'确认发布')
})

test('lost creation receipt survives refresh and reconciles without creating a duplicate',async t=>{
  const {p}=await setup(t)
  let posts=0
  await p.route('**/api/tree',async route=>{
    posts++
    const result=await route.fetch()
    assert.equal(result.status(),200)
    await route.abort()
  },{times:1})
  await button(p,'新建根页面').click()
  await createPage(p,'待核页面')
  await button(p,'核对变更').waitFor()
  await p.reload()
  await button(p,'核对变更').click()
  await activeTab(p,'待核页面')
  assert.equal(posts,1)
  assert.equal((await treeData(p)).notes.filter(n=>n.title==='待核页面').length,1)
  await button(p,'新建根页面').click()
  await createPage(p,'待核页面')
  await p.locator('dialog [role=alert]').filter({hasText:'同名'}).waitFor()
})

test('an unreceived tree change is only retried explicitly with the exact original command',async t=>{
  const {p}=await setup(t)
  const payloads=[]
  await p.route('**/api/tree',async route=>{
    payloads.push(route.request().postData())
    if (payloads.length===1) return route.abort()
    await route.continue()
  })
  await button(p,'新建根页面').click()
  await createPage(p,'计算机')
  await button(p,'核对变更').click()
  await button(p,'重试原操作').waitFor()
  assert.equal(payloads.length,1)
  await button(p,'重试原操作').click()
  await activeTab(p,'计算机')
  assert.equal(payloads.length,2)
  assert.equal(payloads[0],payloads[1])
  assert.equal((await treeData(p)).treeVersion,2)
})

test('a stale tree dialog cannot overwrite a change made on another device',async t=>{
  const {p,open}=await setup(t)
  const home=await open()
  await menu(p,'自由书写','重命名')
  await p.getByLabel('页面标题',{exact:true}).fill('旧设备')
  await menu(home,'自由书写','重命名')
  await home.getByLabel('页面标题',{exact:true}).fill('新设备')
  await button(home,'确认重命名').click()
  await activeTab(home,'新设备')
  await button(p,'确认重命名').click()
  await p.locator('dialog [role=alert]').filter({hasText:'页面树已更新'}).waitFor()
  await button(p,'取消').click()
  await activeTab(p,'新设备')
  assert.equal((await treeData(p)).notes.find(n=>n.id==='scratch').title,'新设备')
})

test('discard waits for the read before leaving; closing an unresolved tab preserves the receipt',async t=>{
  const {p,saved}=await setup(t)
  await type(p,'待核草稿')
  await p.route('**/api/notes/scratch',route=>route.abort(),{times:1})
  await button(p,'保存').click()
  await status(p,'unknown')
  await button(p,'关闭：自由书写').click()
  assert.equal(await button(p,'放弃修改').count(),0)
  await button(p,'保留本机草稿').click()
  await pageTab(p,'自由书写').waitFor({state:'hidden'})
  await treeButton(p,'自由书写').click()
  await button(p,'恢复草稿').click()
  await status(p,'unknown')
  await button(p,'重试原保存').click()
  await status(p,'clean')
  assert.equal((await saved()).text,'待核草稿')
  await type(p,'不保存')
  await draft(p)
  await p.reload()
  await button(p,'放弃草稿').click()
  let resume
  const blocked=new Promise(resolve=>{ resume=resolve })
  await p.route('**/api/notes/scratch', async route=>{await blocked; await route.continue()},{times:1})
  const sent=p.waitForRequest('**/api/notes/scratch')
  await button(p,'确认放弃').click()
  await sent
  await p.keyboard.press('Escape')
  assert.equal(await button(p,'确认放弃').isDisabled(),true)
  resume()
  await status(p,'clean')
  assert.equal(await content(p).innerText(),'待核草稿')
})

const searchBox = p => p.getByRole('combobox',{name:'搜索页面标题、章节或正文'})
async function searchFor(p, query) {
  await p.keyboard.press('Control+k')
  await searchBox(p).fill(query)
}

test('lookup returns to the exact unsaved cursor; only committed content is searchable', async t=>{
  const {p,saved}=await setup(t)
  await type(p,'草稿甲乙')
  await content(p).press('ArrowLeft')
  await draft(p)
  await searchFor(p,'草稿甲乙')
  await p.getByText('没有找到匹配的页面').waitFor()
  await searchBox(p).fill('监听端口')
  await searchBox(p).press('Enter')
  await activeTab(p,'Linux 工具')
  await p.locator('.lookup-match').filter({hasText:'监听端口'}).waitFor()
  assert.match(await p.locator('footer').innerText(),/行 5，/)
  await button(p,'返回「自由书写」').click()
  await activeTab(p,'自由书写')
  await p.keyboard.insertText('中')
  await draft(p)
  assert.equal(await content(p).innerText(),'草稿甲中乙')
  assert.equal((await saved()).text,'')
  await button(p,'保存').click()
  await status(p,'clean')
  await searchFor(p,'草稿甲中乙')
  await p.locator('.search-hit[data-id=scratch]').click()
  await content(p).locator('.lookup-match').waitFor()
  await button(p,'返回原位置').click()
  assert.match(await p.locator('footer').innerText(),/列 5/)
  assert.equal((await saved()).revision,2)
})

test('lookup rejects stale source positions and leaves the target draft untouched', async t=>{
  const {p,open}=await setup(t)
  const home=await open()
  await searchFor(p,'监听端口')
  const result = p.locator('.search-hit[data-id=linux]')
  await result.waitFor()
  await treeButton(home,'Linux 工具').click()
  await activeTab(home,'Linux 工具')
  await type(home,'新版本')
  await button(home,'保存').click()
  await status(home,'clean')
  await p.bringToFront()
  await result.click()
  await p.getByText(/当前页与命中版本不符/).waitFor()
  assert.equal(await p.locator('.lookup-match').count(),0)
  await type(p,'本机补充')
  await draft(p)
  const position=await p.locator('footer').innerText()
  await searchFor(p,'监听端口')
  await result.click()
  await p.getByText(/有本机修改/).waitFor()
  assert.equal(await p.locator('footer').innerText(),position)
  assert.match(await content(p).innerText(),/新版本本机补充/)
})

test('lookup discards stale queries, pages through long documents and falls back to titles offline',async t=>{
  const {p}=await setup(t)
  let release
  const gate=new Promise(resolve=>{release=resolve})
  let acknowledge
  const started=new Promise(resolve=>{acknowledge=resolve})
  await p.route('**/api/search?**', async route=>{
    const first=await route.fetch()
    acknowledge()
    await gate
    await route.fulfill({response:first})
  },{times:1})
  await searchFor(p,'Linux')
  await started
  await searchBox(p).fill('二进制')
  const hits=p.locator('.search-hit')
  await hits.first().waitFor()
  release()
  await button(p,'加载更多').click()
  await hits.nth(20).waitFor()
  assert.equal(await p.locator('.search-hit[data-id=linux]').count(),0)
  await searchBox(p).fill('监听端口')
  await p.locator('.search-hit[data-id=linux]').waitFor()
  await searchBox(p).press('Escape')
  await p.context().setOffline(true)
  try {
    await searchFor(p,'自由')
    await p.getByText(/全文搜索暂不可用/).waitFor()
    await p.locator('.result[data-id=scratch]').click()
    await type(p,'离线草稿')
    await draft(p)
  } finally { await p.context().setOffline(false) }
  await p.reload()
  await button(p,'恢复草稿').click()
  assert.equal(await content(p).innerText(),'离线草稿')
})

test('lookup shows recent pages, merges refreshes and never counts excerpts or rebuilding as reads',async t=>{
  const {p,saved}=await setup(t)
  await p.bringToFront()
  const recent=async()=> (await (await p.request.get(new URL('/api/recent',p.url()).href)).json()).results
  const visits=[]
  p.on('request',req=>{if(req.url().endsWith('/api/visits')) visits.push(req.postDataJSON().id)})
  if (!(await recent()).length) {
    await p.waitForResponse(r=>r.url().endsWith('/api/visits') && r.status()===204)
  }
  const first=(await recent())[0]
  assert.equal(first.id,'scratch')
  assert.equal(first.count,1)
  const reported=p.waitForResponse(r=>r.url().endsWith('/api/visits') && r.status()===204)
  await p.reload()
  await status(p,'clean')
  await reported
  await p.keyboard.press('Control+k')
  await p.locator('.recent-hit[data-id=scratch]').waitFor()
  await searchBox(p).fill('监听端口')
  await p.locator('.search-hit[data-id=linux]').waitFor()
  await button(p,'重建索引').click()
  await p.getByText(/已重建索引/).waitFor()
  const later=await recent()
  assert.equal(later.length,1)
  assert.equal(later[0].count,1)
  assert.equal(later[0].firstAt,first.firstAt)
  assert.ok(later[0].seconds>=first.seconds)
  assert.ok(visits.every(id=>id==='scratch'))
  await p.keyboard.press('Escape')
  await p.route('**/api/visits',route=>route.abort())
  const failed=p.waitForEvent('requestfailed', r=>r.url().endsWith('/api/visits'))
  await type(p,'访问统计失败不妨碍保存')
  await failed
  await button(p,'保存').click()
  await status(p,'clean')
  assert.equal((await saved()).revision,2)
})
