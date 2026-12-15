import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import { extname, resolve } from 'node:path'
import { chromium } from 'playwright-core'
import { build } from 'vite'

// Use the actual desktop entry, not the older Web workspace. Keep the bundle in
// memory so running the UI checks never replaces a desktop build in progress.
let browser
const assets=new Map()
before(async()=>{
  const frontend=resolve(import.meta.dirname,'..')
  const {output}=await build({
    configFile:resolve(frontend,'vite.config.ts'),root:resolve(frontend,'desktop'),
    mode:'desktop',logLevel:'silent',build:{write:false},
  })
  for (const file of output) assets.set('/'+file.fileName,file.type==='chunk'?file.code:file.source)
  browser=await chromium.launch()
})
after(async()=>browser?.close())

async function workspace(t) {
  const p=await browser.newPage({viewport:{width:820,height:540},reducedMotion:'reduce'})
  const errors=[]
  p.on('pageerror',error=>errors.push(error.message))
  t.after(async()=>{await p.close();assert.deepEqual(errors,[])})
  p.setDefaultTimeout(5000)
  const types={'.js':'text/javascript','.html':'text/html','.css':'text/css','.svg':'image/svg+xml'}
  await p.route('**/*',route=>{
    const url=new URL(route.request().url())
    const body=assets.get(url.pathname)
    if (url.hostname!=='desktop.invalid' || body===undefined) return route.abort()
    return route.fulfill({body,contentType:types[extname(url.pathname)]})
  })
  await p.addInitScript(()=>{
    const library='test'
    const pages=[{id:'a',title:'甲',parent:null,revision:1},{id:'b',title:'乙',parent:'a',revision:1}]
    const binding={note:'b',title:'乙',kind:'page',revision:1,anchor:null,start:0,end:3,state:'ok'}
    const point={id:'n',name:'精度',lit:true,home:'a',question:'',aliases:[],visits:null,bindings:[binding],references:[]}
    window.__TAURI_INTERNALS__={
      metadata:{currentWindow:{label:'main'}},transformCallback:()=>1,
      async invoke(cmd,args){
        if(cmd.startsWith('plugin:')) return 1
        if(cmd==='current_library') return null
        if(cmd==='select_library') return {id:library,name:'样例库',pages,treeVersion:1}
        if(cmd==='read_note') return {id:args.id,text:'# 标题\n\n原文',assets:[],revision:1}
        if(cmd==='read_tree') return {library,notes:pages,treeVersion:1}
        if(cmd==='vault' && args.request.action==='status') return {status:{enabled:false,automatic:false}}
        if(cmd==='knowledge'){
          if(args.op==='visit') return {library}
          if(args.op==='targets') return {library,id:args.args.id,text:'原文',revision:1,choices:[]}
          if(args.op==='points.list') return {library,version:1,points:[point]}
          if(args.op==='points.read') return {library,...binding}
          if(args.op==='points.excerpt') return {library,id:'n',...binding,text:'原文'}
        }
        throw new Error('Unexpected desktop operation: '+cmd+' '+args?.op)
      },
    }
  })
  await p.goto('https://desktop.invalid/index.html')
  const click=name=>p.getByRole('button',{name,exact:true}).click()
  return {p,click}
}

test('desktop: narrow writing, stable paper, keyboard source selection and return',async t=>{
  const {p,click}=await workspace(t)
  await click('恢复本机备份')
  await p.getByRole('button',{name:'本机备份',pressed:true}).waitFor()
  await p.keyboard.press('Escape')
  await click('从 GitHub 接入')
  await p.getByRole('button',{name:'GitHub 同步',pressed:true}).waitFor()
  await p.keyboard.press('Escape')
  await click('用三篇示例创建新库')
  await click('展开：甲')
  await click('乙')
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  await p.locator('.outline button').first().waitFor()
  assert.equal(await p.locator('.writing .path').count(),0)
  const paper=()=>p.locator('.workspace').evaluate(el=>getComputedStyle(el).backgroundColor)
  const color=await paper()
  await click('收起侧栏')
  assert.equal(await paper(),color)
  await click('展开侧栏')
  assert.ok(await p.locator('.tools').evaluate(el=>el.scrollWidth<=el.clientWidth))
  await click('查找')
  const replace=p.locator('.cm-editor:visible input[name=replace]')
  assert.equal(await replace.isVisible(),false)
  await click('展开替换')
  await replace.waitFor()
  await p.keyboard.press('Escape')
  await click('插入引用')
  await p.keyboard.press('ArrowDown')
  await p.keyboard.press('Enter')
  assert.equal(await p.locator('dialog[open] .origin strong').innerText(),'乙')
  await p.keyboard.press('Escape')
  await p.locator('.options [aria-selected=true]').filter({hasText:'乙'}).waitFor()
  await p.keyboard.press('Escape')
  await p.locator('dialog[open]').waitFor({state:'hidden'})
})

test('desktop: map controls stay clickable alongside details and Alt+Left returns from the source',async t=>{
  const {p,click}=await workspace(t)
  await click('新建知识库')
  await click('知识云图')
  await click('查看知识点：精度')
  await click('摘录')
  await p.locator('.details .snippet p').filter({hasText:'原文'}).waitFor()
  for (const name of ['缩小云图','放大云图','适应画布']) {
    await p.getByRole('button',{name,exact:true}).click({trial:true})
  }
  await click('打开原文：乙')
  await p.getByRole('button',{name:'返回云图'}).waitFor()
  await p.keyboard.press('Alt+ArrowLeft')
  await p.locator('.details .snippet p').filter({hasText:'原文'}).waitFor()
  await p.keyboard.press('Control+p')
  await p.locator('input[aria-label="查找知识点"]:focus').waitFor()
  await click('查看详情')
  await p.locator('.details').waitFor()
})
