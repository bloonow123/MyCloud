import assert from 'node:assert/strict'
import test from 'node:test'
import { writing as fixture, content as editorContent } from './editor-browser.mjs'

const key='mycloud:desktop:typography'
const note='第一段\n\n\n\n第二段\n\n~~~js\nconst x = 42\n~~~'

async function writing(t) {
  const {p,click,saved,reload}=await fixture(t,{text:note},{text:note},{width:820,height:540})
  const dialog=p.getByRole('dialog',{name:'排版设置'})
  const number=(name,value)=>dialog.getByRole('spinbutton',{name,exact:true}).fill(String(value))
  t.after(()=>assert.deepEqual(saved,[]))
  return {p,click,content:editorContent(p),dialog,number,reload}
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
  await p.waitForFunction(()=>!window.note.view.state.selection.main.empty)
  await click('排版设置')
  await number('渲染字号',20)
  await number('渲染行高',2)
  assert.deepEqual(await typography(first),{...before,size:20,line:40})
  await p.keyboard.press('Escape')
  await dialog.waitFor({state:'hidden'})
  assert.deepEqual(await typography(first),before)
  assert.equal(await p.evaluate(k=>localStorage.getItem(k),key),null)
  await p.waitForFunction(()=>window.note.view.hasFocus)
  assert.equal(await p.evaluate(()=>getSelection().toString()),'第')
  await p.keyboard.insertText('换')
  assert.equal(await first.innerText(),'改换一段')
  await p.keyboard.press('Control+z')
  assert.equal(await first.innerText(),'改第一段')
  await p.keyboard.press('Control+z')
  assert.equal(await first.innerText(),'第一段')
  await p.locator('.status').filter({hasText:'已保存'}).waitFor()
})

test('desktop typography: local preferences survive hidden tabs and reload without changing paragraph navigation',async t=>{
  const {p,click,content,dialog,number,reload}=await writing(t)
  await p.setViewportSize({width:1360,height:860})
  await p.getByRole('tab',{name:'乙'}).click()
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  await content.press('Control+,')
  await dialog.getByRole('combobox',{name:'渲染字体'}).selectOption('SimSun')
  await number('渲染字号',20)
  await number('渲染行高',2)
  await number('段间距',24)
  await number('正文宽度',660)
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
  assert.deepEqual(await typography(first),{font:'霞鹜文楷等宽',size:24,line:33.6})
  assert.equal((await gap.boundingBox()).height,10)
  assert.equal(await content.evaluate(el=>el.offsetWidth),1200)
})

test('desktop typography: source font, line height and preview are independent of rendered code',async t=>{
  const {p,click,content,dialog,number}=await writing(t)
  await p.setViewportSize({width:1210,height:806})
  const first=content.locator('.cm-line').first()
  const before=await typography(first)
  const code=content.locator('.mc-code')
  assert.deepEqual(await typography(code),{font:before.font,size:22.8,line:31.92})
  await click('源码显示')
  assert.deepEqual(await typography(first),{font:before.font,size:14,line:19.6})
  await click('排版设置')
  assert.equal(await dialog.getByRole('button',{name:'源码显示'}).getAttribute('aria-pressed'),'true')
  assert.equal(await dialog.getByRole('spinbutton').count(),2)
  await dialog.getByRole('combobox',{name:'源码字体'}).selectOption('Consolas')
  await number('源码字号',18)
  await number('源码行高',2)
  assert.deepEqual(await typography(dialog.locator('.specimen code')),{font:'Consolas',size:18,line:36})
  await click('应用')
  assert.deepEqual(await typography(first),{font:'Consolas',size:18,line:36})
  await click('即时渲染')
  assert.deepEqual(await typography(first),before)
  assert.deepEqual(await typography(code),{font:before.font,size:22.8,line:31.92})
})

test('desktop typography: read and live use the same scale, including titles, inline code and tables',async t=>{
  const {p,click,content,dialog,number}=await writing(t)
  await p.setViewportSize({width:1250,height:1100})
  const text=['# 概述','## 使用 `mean`','### 示例','#### 标题','##### 标题','###### 标题','',
    '正文 `mean`','','~~~python','print(42)','~~~','','> 引用','','| 名称 | 结果 |','| --- | ---: |','| `mean` | 结果 |'].join('\n')
  await p.evaluate(s=>window.note.reload(s),text)
  await click('排版设置')
  assert.equal(await dialog.getByRole('spinbutton').count(),4)
  await dialog.getByRole('combobox',{name:'渲染字体'}).selectOption('SimSun')
  await number('渲染字号',20)
  await number('渲染行高',1.5)
  const base={font:'SimSun',size:20,line:30}, small={...base,size:19,line:28.5}
  assert.deepEqual(await typography(content.locator('.mc-code')),small)
  await click('应用')
  for (const mode of ['即时渲染','阅读']) {
    await click(mode)
    const titles=content.locator('.mc-heading')
    assert.deepEqual(await titles.evaluateAll(nodes=>nodes.map(n=>parseFloat(getComputedStyle(n).fontSize))),[48,40,32,26,24,22])
    assert.equal(await titles.first().evaluate(el=>getComputedStyle(el).textAlign),'center')
    assert.equal((await typography(titles.locator('.mc-inline-code'))).size,40)
    assert.deepEqual(await typography(content.locator('.mc-inline-code').nth(1)),base)
    assert.deepEqual(await typography(content.locator('.mc-quote')),base)
    assert.deepEqual(await typography(content.locator('.mc-code')),small)
    assert.deepEqual(await typography(content.locator('td').last()),small)
    assert.deepEqual(await typography(content.locator('td .mc-inline-code')),base)
    assert.deepEqual(await content.locator('th').evaluateAll(cells=>cells.map(c=>getComputedStyle(c).textAlign)),['center','right'])
  }
  await click('源码显示')
  assert.deepEqual(await typography(content),{font:'霞鹜文楷等宽',size:14,line:19.6})
  assert.equal(await p.evaluate(()=>window.note.text()),text)
})

test('desktop typography: old local preferences remain usable without inheriting the obsolete block height',async t=>{
  const {p,content,reload,click}=await writing(t)
  const old={textSize:18,textHeight:2,textFont:'SimSun',codeSize:13,codeFont:'Consolas',sourceHeight:1.5,blockHeight:1.25}
  await p.evaluate(([key,old])=>localStorage.setItem(key,JSON.stringify(old)),[key,old])
  await reload()
  assert.deepEqual(await typography(content.locator('.mc-code')),{font:'SimSun',size:17.1,line:34.2})
  await click('源码显示')
  assert.deepEqual(await typography(content),{font:'Consolas',size:13,line:19.5})
  await click('排版设置')
  await click('应用')
  const data=await p.evaluate(k=>JSON.parse(localStorage.getItem(k)),key)
  assert.equal(data.sourceSize,13)
  assert.equal(data.sourceFont,'Consolas')
  assert.ok(!('blockHeight' in data))
})

test('desktop typography: unreadable preferences fall back, failed persistence leaves preview cancellable',async t=>{
  const {p,click,content,dialog,number,reload}=await writing(t)
  await p.evaluate(k=>localStorage.setItem(k,'{bad'),key)
  await reload()
  const first=content.locator('.cm-line').first()
  assert.equal((await typography(first)).size,24)
  await p.evaluate(k=>{
    const write=Storage.prototype.setItem
    Storage.prototype.setItem=function(name,value) {
      if (name===k) throw new DOMException('Quota exceeded','QuotaExceededError')
      write.call(this,name,value)
    }
  },key)
  await click('排版设置')
  await number('渲染字号',22)
  await click('应用')
  await dialog.getByRole('alert').waitFor()
  await click('取消')
  assert.equal((await typography(first)).size,24)
  assert.equal(await p.evaluate(k=>localStorage.getItem(k),key),'{bad')
})

test('desktop typography: narrow preview limits width without clamping the saved preference',async t=>{
  const {p,click,content,dialog,number}=await writing(t)
  await click('排版设置')
  const size=dialog.getByRole('slider',{name:'渲染字号滑块'})
  await size.press('ArrowRight')
  assert.equal((await typography(content)).size,25)
  await number('正文宽度',1000)
  await dialog.getByText(/当前预览宽度/).waitFor()
  assert.ok(await content.evaluate(el=>el.offsetWidth<window.innerWidth))
  await click('应用')
  await p.setViewportSize({width:1440,height:860})
  assert.equal(await content.evaluate(el=>el.offsetWidth),1000)
})
