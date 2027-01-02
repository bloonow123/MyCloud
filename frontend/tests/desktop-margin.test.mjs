import assert from 'node:assert/strict'
import test from 'node:test'
import { writing, content, dirty } from './editor-browser.mjs'

const begin=name=>'<a name="mycloud:'+name+'"></a>'
const end='<!-- /mycloud -->'
const article=[
  '# 概述','',begin('定义域'),'','定义'.repeat(55),'',begin('示例'),'','共同原文','',end,'',end,'',
  begin('数据'),'','| 变量 | 数值 |','| --- | --- |','| x | 1 |','',end,'','总结',
].join('\n')

test('nested point ranges and wrapped source numbers align with text, tables and typography',async t=>{
  const {p,click}=await writing(t,{text:article},{},{width:1160,height:1000})
  const margin=p.locator('.mc-knowledge-margin:visible')
  const number=n=>margin.getByText(String(n),{exact:true})
  await margin.locator('span[title="定义域、示例"]').first().waitFor()
  assert.equal(await number(23).getAttribute('title'),null)
  const ink=n=>number(n).evaluate(el=>getComputedStyle(el).backgroundImage)
  const first=await ink(5),second=await ink(17)
  assert.notEqual(first,second)
  assert.match(await ink(9),/gradient\(.+gradient\(/)
  assert.equal(await number(9).getAttribute('title'),'定义域、示例')
  const paragraph=p.locator('.cm-line').filter({hasText:'定义定义'})
  const wrapped=await paragraph.boundingBox()
  assert.ok(wrapped.height>(await number(9).boundingBox()).height*1.5)
  assert.ok(Math.abs((await number(5).boundingBox()).height-wrapped.height)<2)
  assert.ok((await margin.boundingBox()).width<36)
  const firstCenter=el=>{
    const text=document.createRange()
    text.selectNodeContents(el)
    const first=text.getClientRects()[0]
    return first.y+first.height/2
  }
  const checkFirstLine=async()=>{
    // Mode and typography changes schedule CodeMirror's next measure pass.
    await p.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
    const firstLine=await paragraph.evaluate(firstCenter)
    const digit=await number(5).evaluate(firstCenter)
    assert.ok(Math.abs(digit-firstLine)<2,`first line at ${firstLine}, number at ${digit}`)
  }
  await checkFirstLine()
  for (const n of [1,9,17]) {
    const offset=await number(n).evaluate(el=>{
      const text=document.createRange()
      text.selectNodeContents(el)
      const digit=text.getBoundingClientRect(), row=el.getBoundingClientRect()
      return digit.y+digit.height/2-(row.y+row.height/2)
    })
    assert.ok(Math.abs(offset)<1,`line ${n} is off center by ${offset}px`)
  }


  await p.evaluate(()=>window.note.jump(17))
  // The alignment rule is hidden; the next editable row keeps its source number.
  await number(19).waitFor()
  assert.equal(await number(18).isVisible(),false)
  assert.equal(await number(19).getAttribute('title'),'数据')
  await p.evaluate(()=>window.note.jump(9))
  await click('源码显示')
  await margin.waitFor({state:'hidden'})
  await p.locator('.raw .cm-lineNumbers').getByText('18',{exact:true}).waitFor()
  await click('即时渲染')
  await number(17).waitFor()
  assert.equal(await number(17).getAttribute('title'),'数据')
  await checkFirstLine()
  await click('排版设置')
  await p.getByRole('spinbutton',{name:'渲染字号',exact:true}).fill('14')
  // Ensure the smaller type has been measured before changing line height.
  // Both layouts now fit entirely inside the taller, toolbar-free viewport.
  await checkFirstLine()
  await p.getByRole('spinbutton',{name:'渲染行高',exact:true}).fill('1.2')
  await click('应用')
  await p.getByRole('dialog',{name:'排版设置'}).waitFor({state:'hidden'})
  await checkFirstLine()
  const pane=await p.locator('.cm-scroller:visible').boundingBox()
  await p.mouse.click(pane.x+pane.width/2,pane.y+pane.height-16)
  await p.keyboard.insertText('补充')
  assert.ok((await p.evaluate(()=>window.note.text())).endsWith('总结补充'))
})

test('unsaved edits, tab changes and undo preserve the correct knowledge positions',async t=>{
  const {p}=await writing(t,{text:article})
  const overlap=p.locator('.mc-knowledge-margin:visible span[title="定义域、示例"]')
  const editor=content(p)
  await editor.press('Control+Home')
  await p.keyboard.insertText('序言\n\n')
  await overlap.filter({hasText:'11'}).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.structure.a.points.map(p=>[p.name,p.line,p.endLine])),
    [['定义域',5,15],['示例',9,13],['数据',17,23]])
  await p.getByRole('tab',{name:'乙'}).click()
  assert.equal(await overlap.count(),0)
  await p.getByRole('tab',{name:'甲'}).click()
  await overlap.filter({hasText:'11'}).waitFor()
  await editor.press('Control+z')
  await overlap.filter({hasText:'9'}).waitFor()
  assert.equal(await p.evaluate(()=>window.note.text()),article)
})

test('marker boundaries reveal on click and selection, with no implicit knowledge from code examples',async t=>{
  const text=['引子','',begin('有效'),'','真实内容','',end,'',
    '~~~md',begin('代码'),end,'~~~','',
    '$$','',begin('公式'),end,'','$$','',
    '<!--',begin('示例'),'-->','',
    '$$',begin('未闭合公式'),end].join('\n')
  const {p}=await writing(t,{text})
  await p.waitForFunction(()=>window.structure.a?.points.length===1)
  assert.equal(await p.evaluate(()=>window.structure.a.points[0].name),'有效')
  assert.equal(await p.locator('.mc-boundary').count(),2)
  await p.locator('.mc-boundary').first().click()
  await p.getByText(begin('有效'),{exact:true}).first().waitFor()
  await p.evaluate(()=>window.note.jump(3,1,window.note.text().indexOf('~~~md')-4))
  assert.equal(await p.locator('.mc-boundary').count(),0)
  assert.equal(await p.evaluate(()=>window.note.text()),text)
})

test('collect wraps complete lines, rejects crossed or duplicate ranges and does not save the Markdown',async t=>{
  const {p,notes}=await writing(t,{text:article})
  const collect=(name,from,to)=>p.evaluate(([name,from,to])=>{
    const {view}=window.note
    view.dispatch({selection:{anchor:view.state.doc.line(from).from,head:view.state.doc.line(to).to}})
    return window.note.collect(name)
  },[name,from,to])
  assert.equal(await collect('示例',5,5),false)
  assert.equal(await collect('截断已有点',5,9),false)
  assert.equal(await collect('截断表格',18,18),false)
  assert.equal(await collect('嵌套',5,5),true)
  await dirty(p)
  assert.equal(notes.a.text,article)
  await p.waitForFunction(()=>window.structure.a?.points.length===4)
  const text=await p.evaluate(()=>window.note.text())
  assert.equal(text,article.replace('定义'.repeat(55),begin('嵌套')+'\n\n'+'定义'.repeat(55)+'\n\n'+end))
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),article)
})

test('long outlines include headings below 3000 lines and exclude examples',async t=>{
  const doc=['# 标题','','~~~md','# 代码','~~~','','$$','','## 示例','','$$','','一段\n'.repeat(10000),'## 末尾'].join('\n')
  const {p}=await writing(t,{text:doc})
  await p.waitForFunction(()=>window.structure.a?.headings.length===2)
  const headings=await p.evaluate(()=>window.structure.a.headings)
  assert.deepEqual(headings.map(h=>h.text),['标题','末尾'])
  assert.equal(headings[1].line,doc.split('\n').length)
})
