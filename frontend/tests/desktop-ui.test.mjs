// Exercise the production Vue shell with deterministic interleavings of saves,
// file notifications and UI actions. Disk/rename behavior is tested in Rust.
import {after,before,test} from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {extname,resolve} from 'node:path'
import {build} from 'vite'
import {chromium} from 'playwright-core'

let browser
const files=new Map()
before(async()=>{
  const frontend=resolve(import.meta.dirname,'..')
  const {output}=await build({configFile:resolve(frontend,'vite.config.ts'),root:resolve(frontend,'desktop'),
    logLevel:'silent',build:{write:false}})
  for(const f of output)files.set('/'+f.fileName,f.type==='chunk'?f.code:f.source)
  browser=await chromium.launch()
})
after(()=>browser?.close())
async function launcher(t,notes,width){
  const p=await browser.newPage({viewport:{width,height:width<900?540:760},reducedMotion:'reduce'})
  const errors=[]
  p.on('pageerror',e=>errors.push(e.message))
  t.after(async()=>{await p.close();assert.deepEqual(errors,[])})
  p.setDefaultTimeout(5000)
  const types={'.svg':'image/svg+xml','.js':'text/javascript','.css':'text/css','.woff2':'font/woff2','.html':'text/html'}
  await p.route('**/*',r=>{
    const url=new URL(r.request().url()),body=files.get(url.pathname)
    return body!==undefined&&url.hostname==='desktop.invalid'?r.fulfill({body,contentType:types[extname(url.pathname)]}):r.abort()
  })
  await p.addInitScript(notes=>{
    const disk=window.disk=notes
    let generation=1,active=false,callbackID=0
    const dirs=window.dirs=new Set(Object.keys(notes).filter(n=>n.includes('/')).map(n=>n.split('/')[0]))
    const callbacks=new Map(),listeners=new Map()
    const emit=(event,payload)=>listeners.get(event)?.({event,payload})
    const change=window.change=(path,text)=>{
      if(path){
        if(text===null)delete disk[path]
        else disk[path]=text
      }
      generation++
      emit('library-changed',{session:'1',media:false})
    }
    const snapshot=()=>({name:'笔记',watching:true,session:'1',generation,errors:[],entries:[
      ...Array.from(dirs,path=>({path,dir:true,version:null})),
      ...Object.keys(disk).map(path=>({path,dir:false,version:'v'+disk[path]})),
    ]})
    window.__TAURI_INTERNALS__={
      metadata:{currentWindow:{label:'main'}},
      transformCallback(fn){callbacks.set(++callbackID,fn);return callbackID},
      unregisterCallback(id){callbacks.delete(id)},
      async invoke(cmd,a){
        if(cmd==='plugin:event|listen'){listeners.set(a.event,callbacks.get(a.handler));return a.handler}
        if(cmd==='snap_button'){window.snapRect=a;return}
        if(cmd==='plugin:window|destroy'){window.exited=true;return}
        if(cmd==='plugin:window|is_maximized')return false
        if(cmd==='paste_markdown'){
          window.rebased=a
          return a.text.replace('甲.assets/','乙.assets/')
        }
        if(cmd.startsWith('plugin:'))return
        if(cmd==='current_library')return active?snapshot():null
        if(cmd==='article_changes'){
          window.statusReads=(window.statusReads??0)+1
          return window.changes??[]
        }
        if(cmd==='locate'){
          if(a.url==='目录/')return {folder:'目录'}
          if(a.url==='目录/文章.md')return {path:a.url,line:1,version:'v'+disk[a.url],excerpt:disk[a.url]}
          throw Error('未在知识库中找到该目录')
        }
        if(cmd==='open_web'){window.externalUrl=a.url;return}
        if(cmd==='select_library'){if(window.cancelPicker)return null;active=true;return snapshot()}
        if(cmd==='list_library'){
          if(a.rescan)window.scans=(window.scans??0)+1
          return snapshot()
        }
        if(cmd==='list_points'||cmd==='list_fonts')return []
        if(cmd==='diagnostics')return window.problems
        if(cmd==='read_todos')return {items:[],version:null}
        if(cmd==='organize_files'){
          const r=a.request
          if(r.action==='create'){if(r.dir)dirs.add(r.path);else change(r.path,'')}
          if(r.action==='move'){
            window.beforeMove={...disk}
            if(dirs.delete(r.path))dirs.add(r.to)
            for(const old of Object.keys(disk)){
              if(old!==r.path&&!old.startsWith(r.path+'/'))continue
              disk[r.to+old.slice(r.path.length)]=disk[old]
              delete disk[old]
            }
            change()
          }
          return {warnings:[],updated:[]}
        }
        if(cmd==='read_article'){
          if(window.pauseRead)await new Promise(done=>window.finishRead=done)
          return {text:disk[a.path],version:'v'+disk[a.path]}
        }
        if(cmd==='save_article'){
          const {path,version,text}=a
          if(!(path in disk))return {status:'conflict',disk:null}
          if(version!=='v'+disk[path])return {status:'conflict',disk:{text:disk[path],version:'v'+disk[path]}}
          if(window.delay)await new Promise(done=>window.release=done)
          change(path,text)
          return {status:'saved',version:'v'+text}
        }
        if(cmd==='restore_article'){
          if(a.path in disk)throw Error('目标已存在')
          change(a.path,a.text)
          return 'v'+a.text
        }
        if(cmd==='link_url')return a.target
        if(cmd==='search_library'){
          const groups=Object.keys(disk).filter(path=>disk[path].includes(a.query)).map(path=>({path,version:'v'+disk[path],count:1}))
          return {groups,files:groups.length,total:groups.length}
        }
        if(cmd==='search_hits')return [{line:1,column:1,before:'',after:'内容'}]
        throw Error(cmd)
      }
    }
  },notes)
  await p.goto('https://desktop.invalid/index.html')
  return p
}
async function desk(t,notes={},width=1160){
  const p=await launcher(t,notes,width)
  await p.getByRole('button',{name:'打开知识库'}).click()
  await p.locator('.tree-heading').waitFor()
  return p
}
const content=p=>p.locator('.cm-content:visible')
const open=(p,name)=>p.locator('.page-link').filter({hasText:name}).click()
const status=(p,name)=>p.locator('.status').filter({hasText:name}).waitFor()
async function type(p,text){await p.keyboard.insertText(text)}
async function manage(p,path,action){
  await p.getByRole('button',{name:'管理：'+path,exact:true}).click()
  await p.locator('.file-actions button').filter({hasText:action}).click()
}

test('workspace: no fixed tools, status saves, searches work across the map and the close button protects edits',async t=>{
  const p=await desk(t,{'甲.md':'初稿','领域/文章.md':'文章内容'},820)
  const btn=name=>p.getByRole('button',{name,exact:true})
  await open(p,'甲')
  await p.waitForFunction(()=>window.snapRect?.height>0)
  assert.equal(await p.locator('.tools,.lookup,.selection-menu').count(),0)
  assert.equal(await p.locator('header .tabs').count(),1)
  assert.equal(await p.locator('.tree-heading strong').innerText(),'目录')
  await content(p).press('Control+End')
  await type(p,'续')
  await btn('未保存').click()
  await status(p,'已保存到本机')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'初稿续')
  await content(p).press('Control+End')
  await type(p,'草稿')
  for(const map of [false,true]){
    if(map)await btn('知识云图').click()
    for(const [command,name] of [['Control+p','快速打开'],['Control+Shift+f','全文搜索']]){
      assert.equal(await btn(name).count(),0)
      await p.keyboard.press(command)
      await p.getByRole('textbox',{name}).waitFor()
      await p.keyboard.press('Escape')
      await p.locator('dialog[open]').waitFor({state:'hidden'})
    }
  }
  await p.keyboard.press('Alt+ArrowLeft')
  await content(p).waitFor()
  await btn('关闭 MyCloud').click()
  await p.getByRole('dialog',{name:'退出 MyCloud？'}).waitFor()
  await p.waitForFunction(()=>window.snapRect.height===0)
  assert.equal(await p.evaluate(()=>window.exited),undefined)
  await btn('取消').click()
  await p.waitForFunction(()=>window.snapRect.height>0)
  assert.equal(await content(p).innerText(),'初稿续草稿')
  await btn('关闭 MyCloud').click()
  await btn('保存并退出').click()
  await p.waitForFunction(()=>window.exited)
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'初稿续草稿')
})

test('editor menu preserves selections, inserts at a caret and offers only safe commands in reading mode',async t=>{
  const p=await desk(t,{'甲.md':'测试文字'},820)
  await open(p,'甲')
  const menu=p.locator('.editor-menu')
  const btn=name=>menu.getByRole('button',{name,exact:true})
  const show=()=>content(p).locator('.cm-line').first().click({button:'right',position:{x:9,y:12}})
  await content(p).press('Control+a')
  await show()
  await btn('加粗').click()
  await content(p).press('Control+s')
  await status(p,'已保存到本机')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'**测试文字**')
  await content(p).press('Control+z')
  await content(p).press('Control+End')
  await p.mouse.click(780,436,{button:'right'})
  await btn('插入').hover()
  await btn('表格').click()
  await p.locator('.mc-grid td').first().waitFor()
  await p.getByLabel('显示模式').selectOption('read')
  await show()
  await btn('查找').waitFor()
  assert.equal(await menu.getByRole('button').count(),3)
  assert.equal(await btn('插入').count(),0)
  assert.equal(await btn('粘贴').count(),0)
  await btn('查找').click()
  await p.locator('.cm-search').waitFor()
})

test('clipboard actions keep the source for cross-article links and reject pasting over a changed selection',async t=>{
  const p=await desk(t,{'甲.md':'![图](甲.assets/图.png)','乙.md':''})
  await open(p,'甲')
  // Use a private in-page clipboard, never read/write the host clipboard.
  await p.evaluate(()=>{
    document.execCommand=cmd=>{
      const data=window.copiedData=new DataTransfer()
      const e=new ClipboardEvent(cmd,{bubbles:true,cancelable:true,clipboardData:data})
      document.activeElement.dispatchEvent(e)
      return e.defaultPrevented
    }
    Object.defineProperty(navigator,'clipboard',{value:{read:async()=>{
      if(window.delayRead)await new Promise(resolve=>window.finishPaste=resolve)
      const data=window.copiedData
      return [{types:['text/plain','text/html'],getType:async type=>new Blob([data.getData(type)],{type})}]
    }}})
  })
  const menu=p.locator('.editor-menu')
  const run=async name=>{
    await content(p).locator('.cm-line').first().click({button:'right',position:{x:7,y:10}})
    await menu.getByRole('button',{name,exact:true}).click()
  }
  await p.getByLabel('显示模式').selectOption('raw')
  await content(p).press('Control+a')
  await run('复制')
  await open(p,'乙')
  await p.getByLabel('显示模式').selectOption('raw')
  await run('粘贴')
  await status(p,'未保存')
  assert.equal(await p.evaluate(()=>window.rebased.source),'甲.md')
  assert.equal(await content(p).innerText(),'![图](乙.assets/图.png)')
  await content(p).press('Control+a')
  await p.evaluate(()=>window.delayRead=true)
  await run('粘贴')
  await p.waitForFunction(()=>window.finishPaste!==undefined)
  await content(p).press('Control+End')
  await type(p,'补充')
  await p.evaluate(()=>window.finishPaste())
  await p.locator('.toast').filter({hasText:'重新插入'}).waitFor()
  assert.equal(await content(p).innerText(),'![图](乙.assets/图.png)补充')
})

test('directory links reveal the tree without replacing the active draft',async t=>{
  const note='# 导航\n\n[目录](目录/)\n\n[正文](目录/文章.md)\n\n末段'
  const p=await desk(t,{'首页.md':note,'目录/文章.md':'详情'})
  await open(p,'首页')
  await content(p).press('Control+End')
  await type(p,'继续写')
  const root=p.locator('.tree-heading .root')
  await root.click()
  await p.locator('nav').waitFor({state:'hidden'})
  await p.getByRole('button',{name:'收起侧栏'}).click()
  await p.locator('.mc-link[data-url="目录/"]').click({modifiers:['Control']})
  await p.locator('.node.current .page-link[title="目录"]').waitFor()
  assert.equal(await root.getAttribute('aria-expanded'),'true')
  assert.equal(await p.locator('.page-link[title="目录"]').getAttribute('aria-expanded'),'true')
  await p.locator('.page-link[title="目录/文章.md"]').waitFor()
  assert.match(await content(p).innerText(),/继续写/)
  assert.equal(await p.locator('.tab').count(),1)
  assert.equal(await p.evaluate(()=>window.disk['首页.md']),note)
  await p.getByLabel('显示模式').selectOption('read')
  await root.click()
  await p.locator('.mc-link[data-url="目录/"]').click()
  await p.locator('nav').waitFor()
  await p.locator('.mc-link[data-url="目录/文章.md"]').click()
  await p.locator('.tab.chosen').filter({hasText:'文章'}).waitFor()
})

test('sidebar sash persists, clamps to the window, resets and preserves editor state',async t=>{
  const p=await desk(t,{'首页.md':'# 文档\n\n末段'})
  await open(p,'首页')
  await content(p).press('Control+End')
  await type(p,'草稿')
  const sash=p.getByRole('separator',{name:'侧栏宽度'})
  const width=async()=>Math.round((await p.locator('aside').boundingBox()).width)
  assert.equal((await p.locator('.node').first().boundingBox()).height,27)
  assert.equal((await p.locator('.outline button').first().boundingBox()).height,23)
  assert.equal(await p.locator('.outline-toggle').first().evaluate(e=>e.firstChild.nodeName),'svg')
  const original=await width()
  const rect=await sash.boundingBox()
  await p.mouse.move(rect.x+4,rect.y+40)
  await p.mouse.down()
  await p.mouse.move(rect.x+104,rect.y+40,{steps:6})
  await p.mouse.up()
  assert.equal(await width(),original+100)
  assert.ok((await p.locator('main').boundingBox()).width>=480)
  await p.setViewportSize({width:720,height:540})
  await p.waitForFunction(()=>document.querySelector('aside').offsetWidth<=240)
  await p.setViewportSize({width:1160,height:760})
  await p.waitForFunction(w=>document.querySelector('aside').offsetWidth===w,original+100)
  assert.match(await content(p).innerText(),/草稿/)
  await content(p).press('Control+s')
  await status(p,'已保存到本机')
  await p.reload()
  await p.getByRole('button',{name:'打开知识库'}).click()
  await sash.waitFor()
  assert.equal(await width(),original+100)
  await sash.dblclick()
  assert.equal(await width(),original)
  await sash.press('ArrowLeft')
  assert.equal(await width(),original-10)
  await sash.press('Enter')
  assert.equal(await width(),original)
})

test('Git decorations are independent of unsaved markers and roll up through folders',async t=>{
  const p=await desk(t,{'目录/文章.md':'初稿','冲突.md':'x','未跟踪.md':'y','新增.md':'z'})
  await p.locator('.page-link[title="目录"]').click()
  await open(p,'文章')
  const article=p.locator('.node').filter({has:p.locator('[title="目录/文章.md"]')})
  const root=p.locator('.tree-heading .git-mark')
  await p.evaluate(()=>{window.changes=[
    {path:'目录/文章.md',code:'.M'},{path:'冲突.md',code:'UU'},
    {path:'未跟踪.md',code:'??'},{path:'新增.md',code:'A.'},
  ];window.dispatchEvent(new Event('focus'))})
  await article.locator('[data-status=M]').waitFor()
  assert.equal(await root.innerText(),'●')
  assert.equal(await p.locator('.node [data-status="●"]').count(),1)
  for(const symbol of ['!','A','U'])assert.equal(await p.locator('[data-status="'+symbol+'"]').count(),1)
  const reads=await p.evaluate(()=>window.statusReads)
  await content(p).press('Control+End')
  await type(p,'未存')
  await article.locator('[title="未保存"]').waitFor()
  assert.equal(await article.locator('.git-mark').innerText(),'M')
  assert.equal(await p.evaluate(()=>window.statusReads),reads)
  await p.evaluate(()=>{window.changes=[]})
  await content(p).press('Control+s')
  await root.waitFor({state:'detached'})
  assert.equal(await p.locator('.git-mark').count(),0)
  assert.equal(await article.locator('[title="未保存"]').count(),0)
})

test('About: both licenses are available offline before opening any library',async t=>{
  const p=await launcher(t,{},820)
  const root=resolve(import.meta.dirname,'../..')
  const read=path=>readFileSync(resolve(root,path),'utf8').replaceAll('\r\n','\n')
  const version=JSON.parse(read('frontend/package.json')).version
  assert.ok(read('desktop/Cargo.toml').includes('version = "'+version+'"'))
  await p.getByRole('button',{name:'关于 MyCloud'}).click()
  const dialog=p.getByRole('dialog',{name:'关于 MyCloud'})
  await dialog.getByText('v'+version,{exact:true}).waitFor()
  assert.match(await dialog.locator('.credit').innerText(),/Bloonow · GPT 协助/)
  assert.equal(await dialog.locator('pre').textContent(),read('LICENSE'))
  await dialog.getByRole('button',{name:'第三方声明'}).click()
  const notices=dialog.getByRole('region',{name:'第三方声明'})
  const sections=await notices.locator('pre').allTextContents()
  const originals=[...read('THIRD_PARTY_NOTICES.md').matchAll(/^~~~text\n([\s\S]*?)\n~~~$/gm)]
  assert.ok(originals.length>0)
  assert.deepEqual(sections,originals.map(m=>m[1]))
  const input=dialog.getByRole('textbox',{name:'搜索第三方声明'})
  await input.fill('katex fonts')
  assert.match(await notices.textContent(),/SIL OPEN FONT LICENSE Version 1\.1/)
  await input.fill('WebView2LoaderStatic.lib')
  assert.match(await notices.textContent(),/Microsoft Corporation/)
  await input.fill('z-no-match-z')
  await notices.getByText('未找到匹配的声明').waitFor()
  assert.equal(await p.evaluate(()=>window.externalUrl),undefined)
  await dialog.getByRole('button',{name:'项目主页'}).click()
  assert.equal(await p.evaluate(()=>window.externalUrl),'https://github.com/bloonow123/MyCloud')
  await p.keyboard.press('Escape')
  await dialog.waitFor({state:'detached'})
  assert.deepEqual(await p.evaluate(()=>window.disk),{})
})
test('About: closing from the workspace keeps the unsaved document and restores focus',async t=>{
  const p=await desk(t,{'甲.md':'原文'},820)
  await open(p,'甲')
  assert.deepEqual(await p.getByLabel('显示模式').locator('option').allTextContents(),['即时渲染','源码显示','阅读'])
  await content(p).press('Control+End')
  await type(p,'增补')
  await p.getByRole('button',{name:'排版设置'}).click()
  await p.getByRole('button',{name:'关于 MyCloud'}).click()
  const dialog=p.getByRole('dialog',{name:'关于 MyCloud'})
  await dialog.getByRole('button',{name:'第三方声明'}).click()
  await dialog.getByRole('button',{name:'关闭窗口'}).click()
  await p.getByRole('button',{name:'取消',exact:true}).click()
  await p.waitForFunction(()=>document.activeElement.matches('.cm-content'))
  assert.equal(await content(p).innerText(),'原文增补')
  assert.deepEqual(await p.evaluate(()=>window.disk),{'甲.md':'原文'})
})
test('from empty workspace create folder, create article, save and reopen',async t=>{
  const p=await desk(t,{},820)
  await p.locator('.empty button').filter({hasText:'新建目录'}).click()
  await p.locator('#filename').fill('数学')
  await p.getByRole('button',{name:'创建',exact:true}).click()
  const folder=p.locator('.node').filter({hasText:'数学'})
  await folder.hover()
  await folder.locator('.options').click()
  await p.locator('.file-actions button').filter({hasText:'新建文章'}).click()
  await p.locator('#filename').fill('推导')
  await p.locator('#filename').press('Enter')
  await content(p).waitFor()
  await type(p,'论证')
  await p.keyboard.press('Control+s')
  await status(p,'已保存')
  await p.keyboard.press('Control+w')
  await p.locator('.empty').waitFor()
  await open(p,'推导')
  await content(p).waitFor()
  assert.equal(await content(p).innerText(),'论证')
  assert.deepEqual(await p.evaluate(()=>window.disk),{'数学/推导.md':'论证'})
})
test('windowing, tab position, dirty buffer and selection survive mode changes and cancelled switch',async t=>{
  const p=await desk(t,{'甲.md':'正文','乙.md':'另一篇'})
  await open(p,'甲')
  await content(p).press('Control+End')
  await type(p,'未存')
  await open(p,'乙')
  await p.getByRole('tab',{name:'甲'}).click()
  await p.keyboard.press('Control+/')
  await p.getByLabel('显示模式').selectOption('read')
  await p.keyboard.type('ignored')
  await p.getByLabel('显示模式').selectOption('live')
  await p.getByRole('button',{name:'切换知识库：笔记'}).click()
  await p.getByRole('button',{name:'放弃修改'}).click()
  await p.evaluate(()=>window.cancelPicker=true)
  await p.getByRole('button',{name:'打开知识库'}).click()
  await p.locator('.back').filter({hasText:'返回「'}).click()
  assert.equal(await content(p).innerText(),'正文未存')
  await status(p,'未保存')
  await p.keyboard.press('Control+z')
  await status(p,'已保存')
})
test('the response to a save only acknowledges text at Ctrl+S',async t=>{
  const p=await desk(t,{'甲.md':''})
  await open(p,'甲')
  await content(p).waitFor()
  await type(p,'甲')
  await p.evaluate(()=>window.delay=true)
  await p.keyboard.press('Control+s')
  await p.waitForFunction(()=>!!window.release)
  await type(p,'乙')
  await p.evaluate(()=>window.release())
  await status(p,'未保存')
  assert.equal(await content(p).innerText(),'甲乙')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'甲')
})
test('reload keys never unload the editor, even in a modal; F5 only rescans disk',async t=>{
  const p=await desk(t,{'甲.md':''})
  await open(p,'甲')
  await content(p).waitFor()
  await type(p,'未存')
  const prevented=(key,ctrlKey=false,shiftKey=false)=>p.evaluate(init=>{
    const event=new KeyboardEvent('keydown',{...init,bubbles:true,cancelable:true})
    return !document.activeElement.dispatchEvent(event)
  },{key,ctrlKey,shiftKey})
  assert.ok(await prevented('F5'))
  await p.waitForFunction(()=>window.scans===1)
  assert.ok(await prevented('r',true))
  assert.ok(await prevented('R',true,true))
  assert.ok(await prevented('F5',true))
  await p.keyboard.press('Control+w')
  await p.getByText('关闭文章？').waitFor()
  assert.ok(await prevented('F5'))
  assert.ok(await prevented('r',true))
  await p.getByRole('button',{name:'取消'}).click()
  assert.equal(await p.evaluate(()=>window.scans),1)
  assert.equal(await content(p).innerText(),'未存')
  await status(p,'未保存')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'')
})
test('save and close keeps input made during the watcher readback',async t=>{
  const p=await desk(t,{'甲.md':'','乙.md':'旧'})
  await open(p,'甲')
  await content(p).waitFor()
  await type(p,'第一笔')
  await p.evaluate(()=>{window.delay=true;window.pauseRead=true})
  await p.keyboard.press('Control+w')
  await p.getByRole('button',{name:'保存并关闭'}).click()
  await p.waitForFunction(()=>!!window.release)
  await p.evaluate(()=>window.change('乙.md','新'))
  await p.locator('.sync:enabled').waitFor()
  await p.evaluate(()=>window.release())
  await p.waitForFunction(()=>!!window.finishRead)
  await content(p).press('Control+End')
  await type(p,'第二笔')
  await p.evaluate(()=>{window.delay=false;window.pauseRead=false;window.finishRead()})
  await status(p,'未保存')
  assert.equal(await content(p).innerText(),'第一笔第二笔')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'第一笔')
  await p.keyboard.press('Control+w')
  await p.getByRole('button',{name:'保存并关闭'}).click()
  await p.locator('.empty').waitFor()
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'第一笔第二笔')
})
test('external update and a second external change during conflict require comparing the latest version',async t=>{
  const p=await desk(t,{'外改.md':'甲'})
  await open(p,'外改')
  await content(p).waitFor()
  await p.evaluate(()=>window.change('外改.md','乙'))
  await content(p).getByText('乙',{exact:true}).waitFor()
  await content(p).press('Control+End')
  await type(p,'保留')
  await p.evaluate(()=>window.change('外改.md','丙'))
  await p.getByText('查看差异').click()
  await p.locator('dialog').getByText('丙').waitFor()
  await p.evaluate(()=>window.change('外改.md','丁'))
  await p.getByText('采用磁盘版本',{exact:true}).click()
  await p.locator('dialog').getByText('丁').waitFor()
  await p.getByText('取消',{exact:true}).click()
  assert.equal(await content(p).innerText(),'乙保留')
  await p.keyboard.press('Control+s')
  await p.getByText('覆盖保存',{exact:true}).click()
  await status(p,'已保存')
  assert.equal(await p.evaluate(()=>window.disk['外改.md']),'乙保留')
})
test('global literal search uses a floating grouped view and refuses stale coordinates',async t=>{
  const p=await desk(t,{'一.md':'运算内容','二.md':'正文'})
  await open(p,'一')
  await content(p).press('Control+Home')
  await type(p,'不应覆盖')
  await p.keyboard.press('Control+Shift+f')
  await p.locator('dialog input').fill('运算')
  await p.locator('dialog .group').click()
  await p.locator('dialog .match').click()
  await p.locator('.toast').filter({hasText:'版本已变化'}).waitFor()
  assert.equal(await content(p).innerText(),'不应覆盖运算内容')
})
test('collect pins the original selection across a reload, then allows a fresh undoable selection',async t=>{
  const p=await desk(t,{'甲.md':'量子力学'})
  await open(p,'甲')
  await content(p).press('Control+a')
  const collect=p.getByRole('button',{name:'收为知识点'})
  await content(p).locator('.cm-line').filter({hasText:/天气预报|量子力学/}).first().click({button:'right',position:{x:8,y:11}})
  await collect.click()
  assert.equal(await p.locator('#point-name').inputValue(),'量子力学')
  await p.evaluate(()=>window.change('甲.md','天气预报\n\n量子力学'))
  await content(p).getByText('天气预报').waitFor()
  await p.getByText('插入标记',{exact:true}).click()
  await p.locator('dialog [role=alert]').filter({hasText:'重新选择原文'}).waitFor()
  await p.keyboard.press('Escape')
  await status(p,'已保存')
  await content(p).press('Control+Home')
  await p.keyboard.press('Shift+End')
  await content(p).locator('.cm-line').filter({hasText:/天气预报|量子力学/}).first().click({button:'right',position:{x:8,y:11}})
  await collect.click()
  assert.equal(await p.locator('#point-name').inputValue(),'天气预报')
  await p.getByText('插入标记',{exact:true}).click()
  await status(p,'未保存')
  await content(p).press('Control+z')
  await status(p,'已保存')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'天气预报\n\n量子力学')
})
test('article picker rejects a selection remapped by external reload before choosing a target',async t=>{
  const p=await desk(t,{'甲.md':'首句','乙.md':'目标'})
  await open(p,'甲')
  await content(p).press('Control+a')
  await p.keyboard.press('Control+k')
  const target=p.locator('dialog .results button').filter({hasText:'乙.md'})
  await target.waitFor()
  await p.evaluate(()=>window.change('甲.md','新句\n\n首句'))
  await content(p).getByText('新句').waitFor()
  await target.click()
  await p.locator('.toast').filter({hasText:'重新选择原文'}).waitFor()
  await status(p,'已保存')
  await content(p).press('Control+Home')
  await p.keyboard.press('Shift+End')
  await p.keyboard.press('Control+k')
  await target.click()
  await status(p,'未保存')
  await content(p).press('Control+s')
  await status(p,'已保存')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'[新句](乙.md)\n\n首句')
})
test('move waits for the confirmed original-path save and leaves unrelated drafts untouched',async t=>{
  const p=await desk(t,{'草稿.md':'','旁文.md':'旧','目标/同名.md':'另一篇','同名.md':'原目标'})
  await open(p,'旁文')
  await content(p).press('Control+End')
  await type(p,'未保存')
  await open(p,'草稿')
  await content(p).press('Control+/')
  await type(p,'[引用](同名.md)')
  await manage(p,'草稿.md','移动到')
  await p.locator('#destination').selectOption('目标')
  await p.getByText('保存并移动',{exact:true}).waitFor()
  assert.doesNotMatch(await p.locator('dialog').innerText(),/旁文\.md/)
  await p.keyboard.press('Escape')
  await status(p,'未保存')
  assert.equal(await content(p).innerText(),'[引用](同名.md)')
  assert.equal(await p.evaluate(()=>window.disk['草稿.md']),'')
  await manage(p,'草稿.md','移动到')
  await p.locator('#destination').selectOption('目标')
  await p.evaluate(()=>window.delay=true)
  await p.getByText('保存并移动',{exact:true}).click()
  await p.waitForFunction(()=>!!window.release)
  assert.equal(await p.evaluate(()=>window.beforeMove),undefined)
  await p.evaluate(()=>window.release())
  await p.locator('.tabs [title="目标/草稿.md"]').waitFor()
  await status(p,'已保存')
  assert.equal(await p.evaluate(()=>window.beforeMove['草稿.md']),'[引用](同名.md)')
  assert.equal(await p.evaluate(()=>window.disk['旁文.md']),'旧')
  await open(p,'旁文')
  await status(p,'未保存')
  assert.equal(await content(p).innerText(),'旧未保存')
})
test('directory rename stops on a nested draft conflict; retry saves the right article first',async t=>{
  const p=await desk(t,{'目录/甲.md':'初稿','目录/乙.md':'乙'})
  await open(p,'目录')
  await open(p,'甲')
  await content(p).press('Control+End')
  await type(p,'保留')
  await p.evaluate(()=>window.change('目录/甲.md','外改'))
  await manage(p,'目录','重命名')
  await p.locator('#filename').fill('新目录')
  await p.getByText('保存并重命名',{exact:true}).click()
  const conflict=p.getByRole('dialog',{name:'文件已经变化'})
  await conflict.getByText('取消',{exact:true}).click()
  assert.equal(await p.evaluate(()=>window.beforeMove),undefined)
  assert.equal(await p.evaluate(()=>window.disk['目录/甲.md']),'外改')
  assert.equal(await content(p).innerText(),'初稿保留')
  await p.getByText('保存并重命名',{exact:true}).click()
  await conflict.getByText('覆盖保存',{exact:true}).click()
  await p.locator('dialog').getByText('确定',{exact:true}).click()
  await p.locator('.tabs [title="新目录/甲.md"]').waitFor()
  assert.deepEqual(await p.evaluate(()=>window.disk),{'新目录/甲.md':'初稿保留','新目录/乙.md':'乙'})
})
test('diagnostics allow locating but not repairing an unverified target',async t=>{
  const p=await desk(t,{'甲.md':'[引用](被占用.md)'})
  await p.evaluate(()=>{
    const source={path:'甲.md',line:1,image:false,version:'v'+window.disk['甲.md']}
    window.problems=[
      {...source,target:'被占用.md',message:'暂时无法核对',repairable:false},
      {...source,target:'缺失.md',message:'文章不存在',repairable:true},
    ]
  })
  await p.getByRole('button',{name:'检查链接'}).click()
  const locked=p.locator('.occurrence').filter({hasText:'被占用.md'})
  await locked.waitFor()
  assert.equal(await locked.getByText('修复…').count(),0)
  assert.equal(await p.locator('dialog').getByText('修复…').count(),1)
  await locked.locator('.where').click()
  await content(p).waitFor()
})
test('never shadow an externally removed tab with a new article at its address',async t=>{
  const p=await desk(t,{'甲.md':'内容'})
  await open(p,'甲')
  await content(p).press('Control+End')
  await type(p,'未保存')
  await p.evaluate(()=>window.change('甲.md',null))
  await p.getByText('重新创建…').waitFor()
  await p.keyboard.press('Control+n')
  await p.locator('#filename').fill('甲')
  await p.locator('#filename').press('Enter')
  await p.locator('dialog [role=alert]').filter({hasText:'保留的输入'}).waitFor()
  await p.keyboard.press('Escape')
  await p.getByText('重新创建…').click()
  await p.getByText('重新创建',{exact:true}).click()
  await status(p,'已保存')
  assert.equal(await p.evaluate(()=>window.disk['甲.md']),'内容未保存')
})
test('a missing parent can be recreated without dismissing the draft or replacing an occupied path',async t=>{
  const p=await desk(t,{'旧目录/甲.md':'初稿','目录/甲.md':'其他'})
  await p.locator('.page-link[title="旧目录"]').click()
  await open(p,'甲')
  await content(p).press('Control+End')
  await type(p,'保留')
  await p.evaluate(()=>{window.dirs.delete('旧目录');window.change('旧目录/甲.md',null)})
  const folder=p.getByText('新建父目录…',{exact:true})
  await folder.click()
  assert.equal(await p.locator('#filename').inputValue(),'旧目录')
  await p.keyboard.press('Escape')
  await manage(p,'目录','重命名')
  await p.locator('#filename').fill('旧目录')
  await p.locator('#filename').press('Enter')
  await p.locator('dialog [role=alert]').filter({hasText:'保留的输入'}).waitFor()
  await p.keyboard.press('Escape')
  await folder.click()
  await p.locator('#filename').press('Enter')
  await p.getByText('重新创建…',{exact:true}).waitFor()
  assert.equal(await p.evaluate(()=>window.disk['旧目录/甲.md']),undefined)
  assert.equal(await content(p).innerText(),'初稿保留')
  await p.getByText('重新创建…',{exact:true}).click()
  await p.getByText('重新创建',{exact:true}).waitFor()
  await p.evaluate(()=>window.change('旧目录/甲.md','外部恢复'))
  await p.getByText('重新创建',{exact:true}).click()
  await p.locator('.notice').filter({hasText:'目标已存在'}).waitFor()
  assert.equal(await p.evaluate(()=>window.disk['旧目录/甲.md']),'外部恢复')
  assert.equal(await content(p).innerText(),'初稿保留')
  await p.evaluate(()=>window.change('旧目录/甲.md',null))
  await p.getByText('重新创建…',{exact:true}).click()
  await p.getByText('重新创建',{exact:true}).click()
  await status(p,'已保存')
  assert.deepEqual(await p.evaluate(()=>window.disk),{'旧目录/甲.md':'初稿保留','目录/甲.md':'其他'})
})
