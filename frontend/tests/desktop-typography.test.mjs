import assert from 'node:assert/strict'
import test from 'node:test'
import { workspace } from './desktop-browser.mjs'

const key='mycloud:desktop:typography'
const note='第一段\n\n\n\n第二段\n\n~~~js\nconst x = 42\n~~~'

async function writing(t) {
  const {p,click}=await workspace(t,{sample:true})
  const content=p.locator('.cm-content:visible')
  const dialog=p.getByRole('dialog',{name:'排版设置'})
  const number=(name,value)=>dialog.getByRole('spinbutton',{name,exact:true}).fill(String(value))
  const writes=[]
  t.after(()=>assert.deepEqual(writes,[]))
  await p.exposeFunction('unexpectedWrite',cmd=>writes.push(cmd))
  async function open() {
    await p.evaluate(text=>{
      const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
      ipc.invoke=async(cmd,args)=>{
        if(cmd==='list_fonts') return ['Consolas','Microsoft YaHei','SimSun']
        if(cmd==='read_note') return {id:args.id,text,revision:1,assets:[]}
        if(cmd==='save_note'||cmd==='change_tree'||(cmd==='vault' && args.request.action!=='status')) {
          await window.unexpectedWrite(cmd)
        }
        return invoke(cmd,args)
      }
    },note)
    await click('用三篇示例创建新库')
    await content.waitFor()
  }
  await open()
  return {p,click,content,dialog,number,reload:async()=>{await p.reload();await open()}}
}

const typography=locator=>locator.evaluate(el=>{
  const {fontFamily,fontSize,lineHeight}=getComputedStyle(el)
  return {font:fontFamily.split(',')[0].replaceAll('"',''),size:parseFloat(fontSize),line:parseFloat(lineHeight)}
})

test('desktop typography: live preview and Escape preserve pending edits, selection and undo',async t=>{
  const {p,click,content,dialog,number}=await writing(t)
  const first=content.locator('.cm-line').first()
  const before=await typography(first)
  await content.press('Control+Home')
  await p.keyboard.insertText('改')
  await p.keyboard.press('Shift+ArrowRight')
  await click('排版设置')
  await number('正文字号',20)
  await number('正文行高',2)
  assert.deepEqual(await typography(first),{...before,size:20,line:40})
  await p.keyboard.press('Escape')
  await dialog.waitFor({state:'hidden'})
  assert.deepEqual(await typography(first),before)
  assert.equal(await p.evaluate(k=>localStorage.getItem(k),key),null)
  await content.focus()
  assert.equal(await p.evaluate(()=>getSelection().toString()),'第')
  await p.keyboard.press('Control+z')
  assert.equal(await first.innerText(),'第一段')
  await p.locator('.status').filter({hasText:'已保存到本机'}).waitFor()
})

test('desktop typography: local preferences survive hidden tabs and reload without changing paragraph navigation',async t=>{
  const {p,click,content,dialog,number,reload}=await writing(t)
  await p.setViewportSize({width:1360,height:860})
  await click('展开：甲')
  await click('乙')
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  await click('收起侧栏')
  await content.press('Control+,')
  await dialog.getByRole('combobox',{name:'正文字体'}).selectOption('SimSun')
  await number('正文字号',20)
  await number('正文行高',2)
  await number('段间距',24)
  await number('正文最大宽度',660)
  await click('应用')
  await p.getByRole('tab',{name:'甲'}).click()
  const first=content.locator('.cm-line').first()
  assert.deepEqual(await typography(first),{font:'SimSun',size:20,line:40})
  assert.equal(await content.evaluate(el=>el.offsetWidth),660)
  // Four line breaks form two gaps around one editable empty paragraph.
  const second=content.getByText('第二段',{exact:true})
  assert.equal((await second.boundingBox()).y-(await first.boundingBox()).y,2*(40+24))
  await content.press('Control+Home')
  for (const line of [3,5]) {
    await p.keyboard.press('ArrowDown')
    await p.locator('.stat').filter({hasText:'第 '+line+' 行'}).waitFor()
  }
  await reload()
  assert.deepEqual(await typography(first),{font:'SimSun',size:20,line:40})
  const gap=content.locator('.mc-paragraph-gap').first()
  assert.equal((await gap.boundingBox()).height,24)
  await click('排版设置')
  await click('恢复默认')
  await click('取消')
  assert.equal((await typography(first)).size,20)
  await click('排版设置')
  await click('恢复默认')
  await click('应用')
  await reload()
  assert.equal((await typography(first)).size,17)
  assert.equal((await gap.boundingBox()).height,12)
})

test('desktop typography: source and fenced code share a font but keep independent line heights',async t=>{
  const {p,click,content,dialog,number}=await writing(t)
  await p.setViewportSize({width:1210,height:806})
  const first=content.locator('.cm-line').first()
  const before=await typography(first)
  await click('源码')
  await click('排版设置')
  await click('源码与代码')
  await dialog.getByRole('combobox',{name:'代码字体'}).selectOption('Consolas')
  await number('代码字号',18)
  await number('源码行高',2)
  await number('代码块行高',1.5)
  await click('应用')
  assert.deepEqual(await typography(first),{font:'Consolas',size:18,line:36})
  await click('即时编辑')
  assert.deepEqual(await typography(first),before)
  assert.deepEqual(await typography(content.locator('.mc-code').nth(1)),{font:'Consolas',size:18,line:27})
})

test('desktop typography: unreadable preferences fall back, failed persistence leaves preview cancellable',async t=>{
  const {p,click,content,dialog,number,reload}=await writing(t)
  await p.evaluate(k=>localStorage.setItem(k,'{bad'),key)
  await reload()
  const first=content.locator('.cm-line').first()
  assert.equal((await typography(first)).size,17)
  await p.evaluate(k=>{
    const write=Storage.prototype.setItem
    Storage.prototype.setItem=function(name,value) {
      if (name===k) throw new DOMException('Quota exceeded','QuotaExceededError')
      write.call(this,name,value)
    }
  },key)
  await click('排版设置')
  await number('正文字号',22)
  await click('应用')
  await dialog.getByRole('alert').waitFor()
  await click('取消')
  assert.equal((await typography(first)).size,17)
  assert.equal(await p.evaluate(k=>localStorage.getItem(k),key),'{bad')
})

test('desktop typography: narrow preview limits width without clamping the saved preference',async t=>{
  const {p,click,content,dialog,number}=await writing(t)
  await click('排版设置')
  const size=dialog.getByRole('slider',{name:'正文字号滑块'})
  await size.press('ArrowRight')
  assert.equal((await typography(content)).size,18)
  await number('正文最大宽度',1000)
  await dialog.getByText(/当前预览宽度/).waitFor()
  assert.ok(await content.evaluate(el=>el.offsetWidth<window.innerWidth))
  await click('应用')
  await p.setViewportSize({width:1440,height:860})
  assert.equal(await content.evaluate(el=>el.offsetWidth),1000)
})
