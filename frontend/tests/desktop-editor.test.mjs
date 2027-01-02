import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import { writing, clean, dirty, content, pixel } from './editor-browser.mjs'

async function type(p,text){
  await content(p).press('Control+End')
  await p.keyboard.insertText(text)
}

async function saveCurrent(p){
  await content(p).press('Control+s')
  await clean(p)
}

test('desktop: editing a long note preserves the other tab’s position and untouched Markdown',async t=>{
  const first={text:'# 标题\n\n说明\n\n![图](甲.assets/图片.png)\n\n'+
    '| 十进制整数 | 数值 |\n| --- | --- |\n| 甲 | 1 |\n\n$$\n\\Delta = 2\n$$\n'}
  const long='长文正文\n'.repeat(10000)+'末段'
  const {p,click,notes}=await writing(t,first,{text:long})
  await p.locator('.mc-image img').waitFor()
  await p.locator('.mc-displaymath .katex').waitFor()
  await p.locator('.mc-table td').first().click()
  assert.equal(await p.locator('.mc-cell-active').innerText(),'甲')
  assert.doesNotMatch(await content(p).innerText(),/[|] 十进制整数 /)
  await p.locator('.mc-displaymath').click()
  assert.match(await content(p).innerText(),/\\Delta = /)
  await p.locator('.mc-table').waitFor()
  const position=await p.locator('.stat').innerText()
  await p.getByRole('tab',{name:'乙'}).click()
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  assert.equal(await content(p).count(),1)
  const margin=p.locator('.mc-knowledge-margin:visible')
  const width=(await margin.boundingBox()).width
  await content(p).press('Control+End')
  await p.locator('.stat').filter({hasText:'第 10001 行'}).waitFor()
  const last=margin.getByText('10001',{exact:true})
  await last.waitFor()
  assert.equal((await margin.boundingBox()).width,width)
  assert.ok(await last.evaluate(el=>el.scrollWidth<=el.clientWidth))
  await click('源码显示')
  await click('即时渲染')
  await type(p,'只有最后一行改变。')
  await saveCurrent(p)
  assert.equal(notes.b.text,long+'只有最后一行改变。')
  await p.getByRole('tab',{name:'甲'}).click()
  assert.equal(await p.locator('.stat').innerText(),position)
  assert.deepEqual(notes.a,first)
})

test('desktop: Chinese composition, undo, redo, manual save and reload',async t=>{
  const {p,notes,reload}=await writing(t)
  const cdp=await p.context().newCDPSession(p)
  await content(p).click()
  for(const text of ['you','youxiao','有效']) {
    await cdp.send('Input.imeSetComposition',{text,selectionStart:text.length,selectionEnd:text.length})
  }
  await cdp.send('Input.insertText',{text:'有效精度'})
  await dirty(p)
  assert.equal(notes.a.text,'')
  assert.equal(await content(p).innerText(),'有效精度')
  await p.keyboard.press('Control+z')
  await clean(p)
  await p.keyboard.press('Control+Shift+z')
  await dirty(p)
  await saveCurrent(p)
  await reload()
  await clean(p)
  assert.equal(await content(p).innerText(),'有效精度')
})

test('desktop: formatting starts after the marker and switching mode preserves it',async t=>{
  const {p,click,notes}=await writing(t)
  await content(p).click({button:'right'})
  await click('段落')
  await click('一级标题')
  await p.keyboard.insertText('标题')
  await p.keyboard.press('Enter')
  assert.deepEqual(await caret(p),[3,1])
  await content(p).click({button:'right'})
  await click('段落')
  await click('列表')
  await p.keyboard.insertText('列表项')
  await p.keyboard.press('Control+/')
  await p.locator('.cm-editor.raw').waitFor()
  await p.keyboard.press('Control+/')
  await p.locator('.cm-live:visible').waitFor()
  await saveCurrent(p)
  assert.equal(notes.a.text,'# 标题\n\n- 列表项')
})

test('pasting an image writes it immediately, and its reference remains an unsaved edit',async t=>{
  const {p,images,notes,reload}=await writing(t)
  await content(p).evaluate((el,base64)=>{
    const data=new DataTransfer()
    data.items.add(new File([Uint8Array.from(atob(base64), c=>c.charCodeAt(0))],'图.png',{type:'image/png'}))
    el.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  },pixel)
  await dirty(p)
  await p.waitForFunction(()=>document.querySelector('.mc-image img')?.naturalWidth===1)
  assert.deepEqual(images,['图.png'])
  assert.equal(notes.a.text,'')
  await p.keyboard.press('Control+z')
  await clean(p)
  assert.deepEqual(images,['图.png'])
  await p.keyboard.press('Control+Shift+z')
  await saveCurrent(p)
  assert.equal(notes.a.text,'![图](甲.assets/图.png)\n\n')
  await reload()
  await p.waitForFunction(()=>document.querySelector('.mc-image img')?.naturalWidth===1)
})

// Line numbers are source coordinates. Measure the column on the focused
// plain text line, since the desktop footer does not expose a column.
function caret(p) {
  return p.evaluate(()=>{
    const line=Number(document.querySelector('.stat').innerText.match(/第 (\d+) 行/)[1])
    const {focusNode,focusOffset}=getSelection()
    const row=(focusNode.nodeType===Node.TEXT_NODE ? focusNode.parentElement : focusNode).closest('.cm-line')
    const range=document.createRange()
    range.selectNodeContents(row)
    range.setEnd(focusNode,focusOffset)
    return [line,range.toString().length+1]
  })
}

test('desktop live paragraphs: skip separators, keep empty paragraphs and the preferred column in both directions',async t=>{
  const {p,click,notes,reload}=await writing(t)
  const original='一\n二\n三\n四\n五\n六\n七\n第八行\n甲乙丙第一段\n\n\n\n\n\n甲乙丙第二段\n\n甲乙丙第三段'
  await type(p,original)
  await saveCurrent(p)
  await reload()
  await clean(p)

  // Measure text centers, not the editor's representation of the spaces between them.
  const center=text=>content(p).getByText(text,{exact:true}).evaluate(el=>{
    const range=document.createRange()
    range.selectNodeContents(el)
    const {left,top,height}=range.getBoundingClientRect()
    return {x:left+8,y:top+height/2}
  })
  const eighth=await center('第八行')
  const first=await center('甲乙丙第一段')
  const second=await center('甲乙丙第二段')
  const third=await center('甲乙丙第三段')
  const lineHeight=await content(p).evaluate(el=>parseFloat(getComputedStyle(el).lineHeight))
  const withGap=lineHeight+10
  assert.ok(Math.abs(first.y-eighth.y-lineHeight)<1)
  assert.ok(Math.abs(third.y-second.y-withGap)<1)
  assert.ok(Math.abs((second.y-first.y)/3-withGap)<1)
  await p.mouse.click(second.x,(second.y+third.y)/2)
  assert.ok([15,17].includes((await caret(p))[0]))

  await click('源码显示')
  await content(p).press('Control+Home')
  for(let i=0;i<9;i++) await p.keyboard.press('ArrowDown')
  assert.deepEqual(await caret(p),[10,1])
  await click('即时渲染')
  assert.deepEqual(await caret(p),[11,1])
  await p.keyboard.press('ArrowUp')
  for(let i=0;i<3;i++) await p.keyboard.press('ArrowRight')
  assert.deepEqual(await caret(p),[9,4])
  for(const [key,lines] of [['ArrowDown',[11,13,15,17]],['ArrowUp',[15,13,11,9]]]) {
    for(const line of lines) {
      await p.keyboard.press(key)
      assert.deepEqual(await caret(p),[line,line===11 || line===13 ? 1 : 4])
      const separation=(await center('甲乙丙第二段')).y-(await center('甲乙丙第一段')).y
      assert.equal(separation,second.y-first.y)
    }
  }
  await clean(p)
  assert.equal(notes.a.text,original)
  await content(p).press('Control+End')
  await p.keyboard.press('Home')
  await p.keyboard.press('Shift+ArrowUp')
  assert.deepEqual(await caret(p),[15,1])
  await p.keyboard.insertText('替换')
  await saveCurrent(p)
  assert.equal(notes.a.text,original.replace('甲乙丙第二段\n\n','替换'))
})

test('desktop live paragraphs: consecutive Enter creates editable empty paragraphs without rewriting existing gaps',async t=>{
  const {p,notes,reload}=await writing(t)
  const original='第一段\n\n  \n\n第二段'
  await type(p,original)
  await content(p).press('Control+End')
  await p.keyboard.press('Enter')
  assert.deepEqual(await caret(p),[7,1])
  await p.keyboard.press('Enter')
  assert.deepEqual(await caret(p),[9,1])
  await p.keyboard.insertText('下一段')
  await p.keyboard.press('Shift+Enter')
  await p.keyboard.insertText('同段换行')
  await saveCurrent(p)
  const suffix='\n\n\n\n下一段\n同段换行'
  assert.equal(notes.a.text,original+suffix)
  await reload()
  await clean(p)
  await content(p).press('Control+Home')
  await p.keyboard.press('End')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('中间段落')
  await saveCurrent(p)
  assert.equal(notes.a.text,'第一段\n\n中间段落\n\n  \n\n第二段'+suffix)
})

test('desktop live paragraphs: Backspace and Delete join adjacent paragraphs in one undoable step',async t=>{
  const {p,notes}=await writing(t)
  await type(p,'前段\n\n后段')
  await saveCurrent(p)
  for(const key of ['Backspace','Delete']) {
    await content(p).press(key==='Backspace' ? 'Control+End' : 'Control+Home')
    await p.keyboard.press(key==='Backspace' ? 'Home' : 'End')
    await p.keyboard.press(key)
    assert.equal(await content(p).innerText(),'前段后段')
    assert.deepEqual(await caret(p),[1,3])
    await p.keyboard.press('Control+z')
    await clean(p)
  }
  await type(p,'。')
  await saveCurrent(p)
  assert.equal(notes.a.text,'前段\n\n后段。')
})

test('desktop live paragraphs: multiline input preserves untouched blank lines and Markdown blocks',async t=>{
  const {p,notes,reload}=await writing(t)
  const original='# 标题\n\n## 一\n\n正文\n\n\n\n## 二\n \n$$\nx=1\n$$\n\n结束'
  await type(p,original)
  await saveCurrent(p)
  await content(p).press('Control+Home')
  await p.keyboard.insertText('📝 前言\n\n')
  await saveCurrent(p)
  assert.equal(notes.a.text,'📝 前言\n\n'+original)
  await reload()
  await clean(p)
  await content(p).press('Control+Home')
  await p.keyboard.press('ArrowDown')
  await p.keyboard.press('End')
  await p.keyboard.insertText('\n\n补充')
  await saveCurrent(p)
  assert.equal(notes.a.text,'📝 前言\n\n'+original.replace('# 标题','# 标题\n\n补充'))
})

test('desktop live paragraphs: distinguish a soft break before a paragraph from a split before a soft break',async t=>{
  const {p,notes}=await writing(t)
  for (const [separator,key] of [['\n\n','Shift+Enter'],['\n','Enter']]) {
    await content(p).press('Control+a')
    await p.keyboard.insertText('甲'+separator+'乙')
    await content(p).press('Control+Home')
    await p.keyboard.press('End')
    await p.keyboard.press(key)
    await p.keyboard.insertText('新行')
    await saveCurrent(p)
    const expected=key==='Enter' ? '甲\n\n新行\n乙' : '甲\n新行\n\n乙'
    assert.equal(notes.a.text,expected)
  }
})

test('desktop live paragraphs: wrapped lines, horizontal movement and blank lines inside display math',async t=>{
  const {p,notes}=await writing(t)
  const initial='正文'.repeat(100)+'\n\n末段\n\n$$\na\n\n+b\n$$\n\n结尾'
  await type(p,initial)
  await content(p).press('Control+Home')
  await p.keyboard.press('ArrowDown')
  const [line,column]=await caret(p)
  assert.equal(line,1)
  assert.ok(column>1)
  await content(p).getByText('末段',{exact:true}).click()
  await p.keyboard.press('Home')
  await p.keyboard.press('ArrowLeft')
  assert.deepEqual(await caret(p),[1,201])
  await p.keyboard.press('ArrowRight')
  assert.deepEqual(await caret(p),[3,1])
  await content(p).locator('.mc-displaymath').click()
  await p.keyboard.press('Home')
  assert.deepEqual(await caret(p),[6,1])
  await p.keyboard.press('ArrowDown')
  assert.deepEqual(await caret(p),[7,1])
  await p.keyboard.press('Enter')
  await saveCurrent(p)
  assert.equal(notes.a.text,initial.replace('a\n\n+b','a\n\n\n+b'))
})

test('standalone math after a list protects the example but not the following point',async t=>{
  const text=readFileSync(new URL('../../desktop/tests/fixtures/list-math.md',import.meta.url),'utf8')
  const {p,click}=await writing(t,{text})
  await click('阅读')
  await p.locator('.reading .mc-displaymath').waitFor()
  await p.waitForFunction(()=>window.structure.a?.points[0]?.name==='本篇')
  assert.deepEqual(await p.locator('.reading [data-url]').allTextContents(),['正文'])
  assert.equal(await p.evaluate(()=>window.note.text()),text)
})

test('desktop live Enter starts a paragraph after a finished Markdown block',async t=>{
  const {p,notes}=await writing(t)
  for (const block of [
    '![图](甲.assets/图片.png)', '## 二级**标题**', '标题\n===', '---',
    '~~~js\nlet x = 1\n~~~', '$$\na+b\n$$  ', '$$a+b$$',
  ]) {
    await content(p).press('Control+a')
    await p.keyboard.insertText(block)
    await p.keyboard.press('Enter')
    assert.deepEqual(await caret(p),[block.split('\n').length+2,1],block)
    await p.keyboard.insertText('正文')
    await saveCurrent(p)
    assert.equal(notes.a.text,block+'\n\n正文')
  }
})

test('desktop live headings: Enter above or inside a heading; Backspace demotes before joining',async t=>{
  const {p,notes,click}=await writing(t)
  await type(p,'## Title')
  await p.keyboard.press('ArrowLeft')
  await p.keyboard.press('ArrowLeft')
  await p.keyboard.press('Enter')
  assert.deepEqual(await caret(p),[3,4])
  await saveCurrent(p)
  assert.equal(notes.a.text,'## Tit\n\n## le')
  await p.keyboard.press('Backspace')
  assert.deepEqual(await caret(p),[3,1])
  await saveCurrent(p)
  assert.equal(notes.a.text,'## Tit\n\nle')
  await p.keyboard.press('Backspace')
  assert.deepEqual(await caret(p),[1,7])
  await saveCurrent(p)
  assert.equal(notes.a.text,'## Title')
  await p.keyboard.press('Home')
  for (let i=0;i<3;i++) await p.keyboard.press('ArrowRight')
  await p.keyboard.press('Enter')
  assert.deepEqual(await caret(p),[3,4])
  await saveCurrent(p)
  assert.equal(notes.a.text,'\n\n## Title')
  await click('源码显示')
  await p.keyboard.press('Backspace')
  await saveCurrent(p)
  assert.equal(notes.a.text,'\n\n##Title')
})

test('desktop live Enter keeps Markdown continuations, explicit line breaks and unfinished fences',async t=>{
  const {p,notes}=await writing(t)
  for (const [before,after,key='Enter'] of [
    ['# 标题','\n','Shift+Enter'], ['> 引文','\n>\n> '], ['~~~js\n代码','\n'],
    ['$$\nx','\n'], ['正文  ','\n'],
  ]) {
    await content(p).press('Control+a')
    await p.keyboard.insertText(before)
    await p.keyboard.press(key)
    await p.keyboard.insertText('续写')
    await saveCurrent(p)
    assert.equal(notes.a.text,before+after+'续写')
  }
})

test('desktop live Enter continues lists and quotes before leaving their empty final row',async t=>{
  const {p,notes}=await writing(t)
  for (const [block,continuation] of [
    ['- 项目','- '], ['1. 甲\n2. 乙','3. '], ['> 引文\n>\n> 续写','>\n> '],
  ]) {
    await content(p).press('Control+a')
    await p.keyboard.insertText(block)
    await p.keyboard.press('Enter')
    await saveCurrent(p)
    assert.equal(notes.a.text,block+'\n'+continuation)
    await p.keyboard.press('Enter')
    assert.deepEqual(await caret(p),[block.split('\n').length+2,1],block)
    await p.keyboard.press('Control+z')
    await clean(p)
    await p.keyboard.press('Control+Shift+z')
    await p.keyboard.insertText('正文')
    await saveCurrent(p)
    assert.equal(notes.a.text,block+'\n\n正文')
  }
})

test('desktop live Enter inserts a list item in place and keeps the paragraph after a task list intact',async t=>{
  const {p,notes}=await writing(t)
  await type(p,'1. 甲\n2. 乙')
  await content(p).press('Control+Home')
  await p.keyboard.press('End')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('新项')
  await saveCurrent(p)
  assert.equal(notes.a.text,'1. 甲\n2. 新项\n3. 乙')

  await content(p).press('Control+a')
  await p.keyboard.insertText('- [x] done\n\n后文')
  await content(p).press('Control+Home')
  await p.keyboard.press('End')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('4')
  await p.keyboard.press('Enter')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('5')
  await saveCurrent(p)
  assert.equal(notes.a.text,'- [x] done\n- [ ] 4\n\n5\n\n后文')
})

test('desktop live Enter closes new fences without swallowing following text or duplicating a closing marker',async t=>{
  const {p,notes}=await writing(t)
  for (const [open,close,rest,after] of [
    ['```rust','```','',''], ['$$','$$','\n后文','后文'], ['~~~','~~~','\n\n后文','后文'],
    ['~~~js','~~~','\n~~~\n\n',''], ['$$','$$','\n$$\n\n',''],
  ]) {
    await content(p).press('Control+a')
    await p.keyboard.insertText(open+rest)
    await content(p).press('Control+Home')
    await p.keyboard.press('End')
    await p.keyboard.press('Enter')
    assert.deepEqual(await caret(p),[2,1],open+rest)
    await p.keyboard.insertText('3')
    await saveCurrent(p)
    assert.equal(notes.a.text,open+'\n3\n'+close+'\n\n'+after)
  }
})

test('desktop live Enter preserves code and math lines, Ctrl+Enter leaves the fence without duplicating it or the gap',async t=>{
  const {p,notes,click}=await writing(t)
  for (const [open,close,rest] of [
    ['~~~js','~~~','\n~~~\n\n'], ['$$','$$','\n$$'], ['````ts','````',''], ['$$','$$',''],
    ['~~~','~~~','\n~~~\n\n后文'],
  ]) {
    await click('源码显示')
    await content(p).press('Control+a')
    await p.keyboard.insertText(open+'\nx'+rest)
    await content(p).press('Control+Home')
    await p.keyboard.press('ArrowDown')
    await p.keyboard.press('End')
    await click('即时渲染')
    await p.keyboard.press('Enter')
    await p.keyboard.press('Enter')
    await saveCurrent(p)
    assert.equal(notes.a.text,open+'\nx\n\n'+rest)
    await p.keyboard.press('Control+Enter')
    assert.deepEqual(await caret(p),[7,1])
    if (!rest.endsWith('\n\n')) {
      await p.keyboard.press('Control+z')
      await p.keyboard.press('Control+Shift+z')
      assert.deepEqual(await caret(p),[7,1])
    }
    await p.keyboard.insertText('正文')
    await saveCurrent(p)
    assert.equal(notes.a.text,open+'\nx\n\n\n'+close+'\n\n正文'+(rest.endsWith('后文') ? '\n\n后文' : ''))
  }
})

test('closed fences keep only the code lines while editing and reading, without altering the Markdown',async t=>{
  const doc='前文\r\n\r\n````js\r\nconst n = 1\r\n\r\nlog(n)\r\n````  \r\n\r\n后文'
  const {p,click,notes}=await writing(t,{text:doc})
  const body=content(p),code=body.locator('.mc-code')
  const check=async()=>{
    assert.deepEqual(await code.allTextContents(),['const n = 1','','log(n)'])
    assert.doesNotMatch(await body.innerText(),/```|js/)
    const margin=p.locator('.mc-knowledge-margin:visible')
    await margin.getByText('6',{exact:true}).waitFor()
    await margin.getByText('3',{exact:true}).waitFor({state:'hidden'})
    await margin.getByText('7',{exact:true}).waitFor({state:'hidden'})
    assert.deepEqual(await margin.locator('span:visible').allTextContents(),['1','4','5','6','9'])
    assert.ok(await code.first().locator('span').count()>0)
  }
  await check()
  await code.last().click()
  await check()
  await p.keyboard.press('End')
  await p.keyboard.insertText(';')
  await click('阅读')
  assert.doesNotMatch(await body.innerText(),/```|js/)
  assert.equal(await code.last().innerText(),'log(n);')
  await click('源码显示')
  assert.match(await body.innerText(),/````js/)
  await click('即时渲染')
  await p.keyboard.press('Control+z')
  await clean(p)
  await check()
  await p.keyboard.press('Control+Shift+z')
  await saveCurrent(p)
  assert.equal(notes.a.text,doc.replace('log(n)','log(n);'))
})

test('hidden fences: arrows cross delimiters and unselected deletion cannot join code with prose',async t=>{
  const doc='上文\n\n~~~js\nfirst\nlast\n~~~\n\n下文'
  const {p}=await writing(t,{text:doc})
  await content(p).press('Control+Home')
  await p.keyboard.press('End')
  await p.keyboard.press('Delete')
  await p.keyboard.press('ArrowRight')
  assert.deepEqual(await caret(p),[4,1])
  await p.keyboard.press('Backspace')
  await p.keyboard.press('ArrowLeft')
  assert.deepEqual(await caret(p),[1,3])
  await content(p).press('Control+End')
  await p.keyboard.press('Home')
  await p.keyboard.press('Backspace')
  await p.keyboard.press('ArrowLeft')
  assert.deepEqual(await caret(p),[5,5])
  await p.keyboard.press('Delete')
  await p.keyboard.press('ArrowRight')
  assert.deepEqual(await caret(p),[8,1])
  assert.equal(await p.evaluate(()=>window.note.text()),doc)
  await p.evaluate(()=>window.note.jump(3,4,2))
  assert.match(await content(p).innerText(),/~~~js/)
  await p.evaluate(()=>window.note.jump(4))
  assert.doesNotMatch(await content(p).innerText(),/~~~/)
})

test('an empty fenced pair accepts text without modifying the language; incomplete and indented code stay literal',async t=>{
  const {p,notes,click}=await writing(t,{text:'~~~js\n~~~'})
  const body=content(p)
  await body.press('Control+Home')
  await p.keyboard.press('Backspace')
  await p.keyboard.press('Delete')
  await p.keyboard.insertText('x')
  await saveCurrent(p)
  assert.equal(notes.a.text,'~~~js\nx\n~~~')
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),'~~~js\n~~~')
  await click('源码显示')
  await body.press('Control+Home')
  await click('即时渲染')
  await p.keyboard.insertText('y')
  await saveCurrent(p)
  assert.equal(notes.a.text,'~~~js\ny\n~~~')
  const unfinished='    原样保留\n\n~~~python\nprint(1)'
  await p.evaluate(s=>window.note.reload(s),unfinished)
  assert.match(await body.innerText(),/原样保留/)
  assert.match(await body.innerText(),/~~~python/)
  await body.press('Control+End')
  await p.keyboard.press('Control+Enter')
  await p.keyboard.insertText('后文')
  await saveCurrent(p)
  assert.equal(notes.a.text,unfinished+'\n~~~\n\n后文')
  assert.doesNotMatch(await body.innerText(),/~~~/)
})

test('Chinese composition at a missing code line or after a pasted fence commits once and cancels cleanly',async t=>{
  const empty='~~~js\n~~~', block='~~~js\ncode\n~~~'
  const {p}=await writing(t,{text:empty})
  const ime=await p.context().newCDPSession(p)
  const compose=async text=>ime.send('Input.imeSetComposition',{text,selectionStart:text.length,selectionEnd:text.length})
  for (const [before,after] of [[empty,'~~~js\n你好\n~~~'],[block,block+'\n\n你好']]) {
    if (before===block) {
      await content(p).press('Control+a')
      await p.keyboard.insertText(block)
    }
    await compose('ni')
    await compose('nihao')
    await compose('')
    assert.equal(await p.evaluate(()=>window.note.text()),before)
    await compose('ni')
    await compose('nihao')
    await ime.send('Input.insertText',{text:'你好'})
    assert.equal(await p.evaluate(()=>window.note.text()),after)
  }
  await ime.detach()
})

test('display math previews each edit below the source; unfinished input remains editable',async t=>{
  const doc='序言\n\n$$\nx+1\n$$\n\n正文 $x+1$'
  const {p,click,notes}=await writing(t,{text:doc})
  await p.locator('.mc-displaymath').click()
  const result=p.locator('.mc-math-result')
  const source=content(p).locator('.mc-math-source').nth(1)
  await result.locator('.katex').waitFor()
  assert.ok((await source.boundingBox()).y<(await result.boundingBox()).y)
  await p.keyboard.press('End')
  await p.keyboard.insertText('+\\frac{2}')
  assert.match(await result.innerText(),/暂时无法预览/)
  await p.keyboard.insertText('{3}')
  assert.equal(await result.locator('annotation').textContent(),'x+1+\\frac{2}{3}')
  await saveCurrent(p)
  assert.equal(notes.a.text,doc.replace('x+1','x+1+\\frac{2}{3}'))
  await p.locator('.mc-inlinemath').click()
  assert.equal(await result.count(),0)
  assert.equal(await p.locator('.mc-inlinemath').count(),0)
  assert.equal(await p.locator('.mc-displaymath .katex').count(),1)
  await click('阅读')
  assert.equal(await p.locator('.mc-inlinemath .katex').count(),1)
  await click('源码显示')
  assert.equal(await p.locator('.katex').count(),0)
})

test('a table at the start of the note accepts the first keystroke inside the first cell',async t=>{
  const doc='| 名称 | 数值 |\n| --- | --- |\n| 甲 | 1 |'
  const {p,notes}=await writing(t,{text:doc})
  await p.keyboard.insertText('项目')
  assert.equal(await p.locator('.mc-grid th').first().innerText(),'项目名称')
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),doc)
  // External reload preserves the old source column. Reproduce an empty
  // note replaced by a table while the caret is still at column zero.
  await p.evaluate(()=>window.note.reload(''))
  await p.evaluate(text=>window.note.reload(text),'||值|\n|---|---|\n|甲|1|')
  await p.keyboard.insertText('名称')
  await saveCurrent(p)
  assert.equal(notes.a.text,'|名称|值|\n|---|---|\n|甲|1|')
})

test('live table: Enter moves down, Ctrl+Enter inserts below, Tab wraps and Shift+Enter stays in the cell',async t=>{
  const table='| A | B |\n| --- | --- |\n| a\\|b | c |\n| d | e |'
  const {p,notes}=await writing(t,{text:table+'\n\n下文'})
  const key=k=>p.keyboard.press(k)
  const selected=()=>p.evaluate(()=>getSelection().toString())
  await content(p).press('Control+Home')
  await key('Enter')
  assert.equal(await selected(),'a\\|b')
  await key('Tab')
  assert.equal(await selected(),'c')
  await key('Enter')
  assert.equal(await selected(),'e')
  await key('Shift+Tab')
  assert.equal(await selected(),'d')
  await key('Shift+Tab')
  assert.equal(await selected(),'c')
  await key('Control+Enter')
  await p.keyboard.insertText('新')
  await key('Shift+Enter')
  await p.keyboard.insertText('行')
  await key('Tab')
  await key('Tab')
  assert.equal(await selected(),'d')
  await key('Tab')
  await key('Tab')
  await p.keyboard.insertText('末')
  await key('Enter')
  await p.keyboard.insertText('接')
  await saveCurrent(p)
  assert.equal(notes.a.text,table.replace('| d', '| 新<br />行 |  |\n| d')+'\n| 末 |  |\n\n接下文')
  assert.equal(await p.locator('.mc-table td').filter({hasText:'新'}).locator('br').count(),1)
})

test('live table: a soft break preserves the selected value and leaving protects a following heading',async t=>{
  const {p,notes}=await writing(t,{text:'| A | B |\n| --- | --- |\n| 内容 | 2 |\n\n## 下一节'})
  await content(p).press('Control+Home')
  await p.keyboard.press('Enter')
  await p.keyboard.press('Shift+Enter')
  await p.keyboard.insertText('续行')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('段落')
  await saveCurrent(p)
  assert.equal(notes.a.text,'| A | B |\n| --- | --- |\n| 内容<br />续行 | 2 |\n\n段落\n\n## 下一节')
})

test('live table: create from a pipe header, exit at document end, keep source editing literal',async t=>{
  const {p,notes,click}=await writing(t)
  await type(p,'| 名称 | 数值 |')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('甲')
  await p.keyboard.press('Tab')
  await p.keyboard.insertText('1')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('正文')
  await saveCurrent(p)
  assert.equal(notes.a.text,'| 名称 | 数值 |\n| --- | --- |\n| 甲 | 1 |\n\n正文')
  await click('源码显示')
  await content(p).press('Control+Home')
  await p.keyboard.press('End')
  await p.keyboard.press('Enter')
  await saveCurrent(p)
  assert.match(notes.a.text,/数值 \|\n\n\| ---/)
})

test('desktop live Enter is undoable; source, code and list keep their own newline rules',async t=>{
  const {p,click,notes}=await writing(t)
  await type(p,'正文')
  await content(p).press('Enter')
  await content(p).press('Control+z')
  assert.equal(await content(p).innerText(),'正文')
  await click('源码显示')
  await content(p).press('Enter')
  await p.keyboard.insertText('同一段\n\n~~~js\n代码\n\n\n\n~~~\n\n- 甲')
  await click('即时渲染')
  assert.equal(await content(p).locator('.mc-code').count(),4)
  await content(p).press('Control+End')
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('乙')
  await saveCurrent(p)
  assert.equal(notes.a.text,'正文\n同一段\n\n~~~js\n代码\n\n\n\n~~~\n\n- 甲\n- 乙')
  for (const opening of ['~~~js','$$']) {
    const unfinished=opening+'\n内容\n\n'
    await content(p).press('Control+a')
    await p.keyboard.insertText(unfinished)
    await p.keyboard.press('Enter')
    await saveCurrent(p)
    assert.equal(notes.a.text,unfinished+'\n')
  }
})

test('mixed CRLF, LF, bare CR and BOM survive edits, undo, saving an in-flight revision, and reload',async t=>{
  const original='\uFEFF有💡\r\n中间行  \n尾行\r尾段\r\n'
  const {p,click}=await writing(t,{text:original})
  await click('源码显示')
  await p.evaluate(()=>window.note.jump(2,1,3))
  await p.keyboard.insertText('新行')
  const interim=original.replace('中间行','新行')
  assert.equal(await p.evaluate(()=>window.note.text()),interim)
  await p.keyboard.press('Enter')
  await p.keyboard.insertText('乙')
  const after=interim.replace('新行','新行\n乙')
  await p.evaluate(text=>window.note.markSaved(text),interim)
  assert.deepEqual(await p.evaluate(()=>[window.note.text(),window.note.isDirty()]),[after,true])
  await p.evaluate(()=>window.note.markSaved(window.note.text()))
  await content(p).press('Control+a')
  await p.keyboard.insertText('替换全文')
  await p.keyboard.press('Control+z')
  assert.deepEqual(await p.evaluate(()=>[window.note.text(),window.note.isDirty()]),[after,false])
  await p.keyboard.press('Control+Home')
  await p.keyboard.press('End')
  await p.keyboard.insertText('。')
  assert.equal(await p.evaluate(()=>window.note.text()),after.replace('有💡','有💡。'))
  await p.evaluate(text=>window.note.reload(text),original)
  assert.deepEqual(await p.evaluate(()=>[window.note.text(),window.note.isDirty()]),[original,false])
  await content(p).press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),original)
})

test('reading mode retains unsaved input, selection and history but prevents edits',async t=>{
  const {p,click,notes}=await writing(t,{text:'这里有 $x$ 和 $y$。'})
  await p.keyboard.insertText('开头')
  await p.evaluate(()=>window.note.jump(1,2,4))
  const selection=()=>p.evaluate(()=>{
    const s=window.note.view.state.selection.main
    return [s.anchor,s.head,window.note.text()]
  })
  const before=await selection()
  await click('阅读')
  assert.equal(await p.locator('.reading .mc-inlinemath').count(),2)
  await p.keyboard.type('oops')
  await p.keyboard.press('Control+z')
  await p.evaluate(()=>{
    const {view}=window.note
    view.dispatch(view.state.replaceSelection('错误'))
    window.note.run('bold')
    window.note.insertLink('[不应写入](甲.md)')
    window.note.collect('不应创建')
  })
  assert.deepEqual(await selection(),before)
  await click('源码显示')
  await click('即时渲染')
  assert.deepEqual(await selection(),before)
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),notes.a.text)
  await clean(p)
})

test('Ctrl+/ never comments text; pasting a URL over a selection replaces it verbatim',async t=>{
  const {p}=await writing(t,{text:'理想 示例'})
  await content(p).press('Control+/')
  await p.locator('.cm-editor.raw:visible').waitFor()
  await p.keyboard.press('Control+/')
  assert.equal(await p.evaluate(()=>window.note.text()),'理想 示例')
  await p.evaluate(()=>{
    window.note.jump(1,1,2)
    const data=new DataTransfer()
    data.setData('text/plain','https://example.org/')
    window.note.view.contentDOM.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  })
  assert.equal(await p.evaluate(()=>window.note.text()),'https://example.org/ 示例')
  await p.keyboard.press('Control+z')
  await clean(p)
})

test('tables combine multiple formulas, escaped separators, emphasis, ordinary links and empty cells',async t=>{
  const doc='序\n\n| 名称 | 公式 | 备注 |\n| --- | --- | --- |\n|  | **当** $x>0$ 时输出 $x^2$ | a\\|b [链接](跳转.md) |'
  const {p}=await writing(t,{text:doc})
  const cells=p.locator('.mc-table td')
  assert.equal(await cells.count(),3)
  assert.equal(await cells.nth(1).locator('.katex').count(),2)
  assert.equal(await cells.nth(1).locator('.mc-strong').innerText(),'当')
  assert.equal(await cells.nth(2).innerText(),'a|b 链接')
  await cells.nth(2).getByText('链接').click({modifiers:['Control']})
  assert.deepEqual(await p.evaluate(()=>window.urls),['跳转.md'])
  await cells.nth(1).click({position:{x:244,y:16}})
  assert.equal(await cells.nth(1).locator('.katex').count(),2)
  await cells.nth(1).locator('.mc-inlinemath').nth(1).click()
  assert.equal(await p.evaluate(()=>window.note.view.state.selection.main.head),doc.indexOf('$x^2$')+1)
  assert.equal(await cells.nth(1).locator('.katex').count(),1)
  assert.match(await cells.nth(1).innerText(),/\$x\^2\$/)
  await p.keyboard.insertText('2')
  assert.equal(await p.evaluate(()=>window.note.text()),doc.replace('$x^2$','$2x^2$'))
  await cells.first().click()
  assert.equal(await cells.nth(1).locator('.katex').count(),2)
  await p.keyboard.insertText('前缀')
  assert.equal(await p.evaluate(()=>window.note.text()),doc.replace('$x^2$','$2x^2$').replace('|  |','| 前缀 |'))
})

test('live cells keep Chinese composition, spaces, undo and source boundaries in one document',async t=>{
  const doc='引言\n\n| 名称 | 公式 |\n| --- | --- |\n|  | $x$ |\n\n下一段'
  const {p,click,notes}=await writing(t,{text:doc})
  const cell=p.locator('.mc-grid td').first()
  await cell.click()
  await p.keyboard.press('Backspace')
  await p.keyboard.press('Delete')
  assert.equal(await p.evaluate(()=>window.note.text()),doc)
  const ime=await p.context().newCDPSession(p)
  for(const text of ['ce','ceshi']){
    await ime.send('Input.imeSetComposition',{text,selectionStart:text.length,selectionEnd:text.length})
  }
  await ime.send('Input.insertText',{text:'测试'})
  await ime.detach()
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),doc)
  await p.keyboard.press('Control+Shift+z')
  await p.keyboard.type(' A B')
  await p.keyboard.press('ArrowRight')
  assert.equal(await p.locator('.mc-cell-active').getAttribute('data-col'),'1')
  assert.equal(await p.locator('.mc-grid td .katex').count(),1)
  await saveCurrent(p)
  assert.equal(notes.a.text,doc.replace('|  |','| 测试 A B |'))
  await click('源码显示')
  assert.equal(await p.locator('.mc-grid').count(),0)
  assert.match(await content(p).innerText(),/\| 测试 A B \| \$x\$ \|/)
  await click('阅读')
  await p.locator('.reading table td').first().click()
  assert.equal(await p.locator('.mc-cell-active').count(),0)
  assert.equal(await p.evaluate(()=>window.note.text()),notes.a.text)
})

test('single-cell paste escapes pipes and breaks, preserves other cells and round-trips through undo',async t=>{
  const doc='| A | B |\r\n| --- | --- |\r\n|  | 原文 |\r\n\r\n结尾'
  const {p,notes}=await writing(t,{text:doc})
  const cell=p.locator('.mc-cell').nth(2)
  await cell.click()
  await p.evaluate(()=>{
    const data=new DataTransfer()
    data.setData('text/plain','a|b\\|c\r\n续')
    window.note.view.contentDOM.dispatchEvent(new ClipboardEvent('paste',{bubbles:true,cancelable:true,clipboardData:data}))
  })
  const expected=doc.replace('|  |','| a\\|b\\|c<br />续 |')
  assert.equal(await p.evaluate(()=>window.note.text()),expected)
  assert.equal(await cell.innerText(),'a|b|c\n续')
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),doc)
  await p.keyboard.press('Control+Shift+z')
  await p.keyboard.press('Backspace')
  await p.keyboard.press('Backspace')
  await saveCurrent(p)
  assert.equal(notes.a.text,expected.replace('<br />续',''))
  assert.equal(await p.locator('.mc-grid td').count(),2)
})

test('links use visible aliases, decoded destinations and hover previews; examples remain source',async t=>{
  const text=['引言','','[别名](<目录/文章 名.md#mycloud:定义>) [转义](文&amp;章%20名.md) [说明][id]','',
    '[id]: 示例.md','','~~~js','[代码](跳转.md)','~~~'].join('\n')
  const {p,click}=await writing(t,{text})
  const a=p.locator('.mc-link').filter({hasText:'别名'})
  await a.hover()
  await p.locator('.mc-tooltip .katex').waitFor()
  await a.click({modifiers:['Control']})
  await click('阅读')
  await p.locator('.mc-link').filter({hasText:'转义'}).click()
  await p.locator('.mc-link').filter({hasText:'说明'}).click()
  assert.deepEqual(await p.evaluate(()=>window.urls),['目录/文章 名.md#mycloud:定义','文&章%20名.md','示例.md'])
  assert.equal(await p.locator('.mc-code .mc-link').count(),0)
  assert.equal(await p.evaluate(()=>window.note.text()),text)
})

test('confirmed cross-article paste can rebase text, without rewriting existing references or copying destinations blindly',async t=>{
  const text='![图](甲.assets/图.png)'
  const {p}=await writing(t,{text})
  await p.evaluate(()=>{
    window.note.jump(1,1,window.note.text().length)
    const data=window.clip=new DataTransfer()
    window.note.view.contentDOM.dispatchEvent(new ClipboardEvent('copy',{clipboardData:data,bubbles:true,cancelable:true}))
  })
  await p.getByRole('tab',{name:'乙'}).click()
  await p.evaluate(()=>window.note.view.contentDOM.dispatchEvent(new ClipboardEvent('paste',{clipboardData:window.clip,bubbles:true,cancelable:true})))
  await dirty(p)
  assert.equal(await p.evaluate(()=>window.note.text()),'![图](乙.assets/图.png)')
  await p.getByRole('tab',{name:'甲'}).click()
  assert.equal(await p.evaluate(()=>window.note.text()),text)
})

async function copyRange(p,from,to,event='copy') {
  await p.evaluate(([from,to,event])=>{
    const {view}=window.note
    view.dispatch({selection:{anchor:from,head:to}})
    window.clip=new DataTransfer()
    view.contentDOM.dispatchEvent(new ClipboardEvent(event,{clipboardData:window.clip,bubbles:true,cancelable:true}))
  },[from,to,event])
}
async function pasteAt(p,from,to=from) {
  await p.evaluate(([from,to])=>{
    const {view}=window.note
    view.dispatch({selection:{anchor:from,head:to}})
    view.contentDOM.dispatchEvent(new ClipboardEvent('paste',{clipboardData:window.clip,bubbles:true,cancelable:true}))
  },[from,to])
}

test('cross-article cut snapshots out-of-selection definitions from the unsaved source, not the destination',async t=>{
  const part='[**说明**][Guide] ![图][pic] [Guide][] [Guide] [0,1]'
  const source=part+'\n\n[guide]: <旧 文.md> "提示"\n[pic]: 甲.assets/图.png'
  const target='乙文\n\n[guide]: 错.md\n[pic]: 错.png\n\n'
  const {p}=await writing(t,{text:source},{text:target})
  await p.evaluate(()=>{
    // Copy immediately, without waiting for the asynchronous outline to catch up.
    const {view}=window.note
    const from=view.state.doc.toString().indexOf('旧')
    view.dispatch({changes:{from,to:from+1,insert:'新&amp;'}})
    window.clip=new DataTransfer()
    view.dispatch({selection:{anchor:0,head:view.state.doc.line(1).to}})
    view.contentDOM.dispatchEvent(new ClipboardEvent('cut',{clipboardData:window.clip,bubbles:true,cancelable:true}))
    window.pasteFrom=async(from,text)=>{
      window.received=[from,text]
      return text.replace('甲.assets','乙.assets')
    }
  })
  assert.equal(await p.evaluate(()=>window.clip.getData('text/plain')),part)
  assert.equal(await p.evaluate(()=>window.note.text()),source.slice(part.length).replace('旧','新&amp;'))
  await p.getByRole('tab',{name:'乙'}).click()
  await pasteAt(p,target.length)
  const dest='(<新&amp; 文.md> "提示")'
  const inline='[**说明**]'+dest+' ![图](甲.assets/图.png) [Guide]'+dest+' [Guide]'+dest+' [0,1]'
  await dirty(p)
  assert.deepEqual(await p.evaluate(()=>window.received),['甲.md',inline])
  assert.equal(await p.evaluate(()=>window.note.text()),target+inline.replace('甲.assets','乙.assets'))
  assert.deepEqual(await p.evaluate(()=>window.warnings),[])
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),target)
})

test('a copied definition keeps its own uses without taking over the destination’s existing labels',async t=>{
  const part='[![图][图源]][文] ![图源][] ![图源]\n\n[图源]: 甲.assets/图.png "插图"\n[文]: 甲.md\n\n'
  const target='![原图][图源] [图源-2]\n\n[图源]: 原图.png'
  const {p}=await writing(t,{text:part},{text:target})
  await copyRange(p,0,part.length)
  await p.getByRole('tab',{name:'乙'}).click()
  await pasteAt(p,0)
  await dirty(p)
  const expected='[![图][图源-3]][文] ![图源][图源-3] ![图源][图源-3]\n\n[图源-3]: 乙.assets/图.png "插图"\n[文]: 甲.md\n\n'
  assert.equal(await p.evaluate(()=>window.note.text()),expected+target)
  await p.waitForFunction(()=>window.images.includes('乙.assets/图.png') && window.images.includes('原图.png'))
  assert.deepEqual(await p.evaluate(()=>window.warnings),[])
  assert.equal(await p.evaluate(()=>window.clip.getData('text/plain')),part)
  // Replacing all of the destination removes the competing definition.
  await pasteAt(p,0,expected.length+target.length)
  assert.equal(await p.evaluate(()=>window.note.text()),part.replace('甲.assets','乙.assets'))
})

test('only real reference uses change on internal cross-article paste; examples and same-note paste stay literal',async t=>{
  const part='[正文][r]\n\n`[代码][r]`\n\n~~~md\n[例][r]\n~~~\n\n$$\n[公式][r]\n$$\n\n<!-- [注释][r] -->'
  const source=part+'\n\n[r]: 文件.md\n\n'
  const {p}=await writing(t,{text:source})
  await copyRange(p,0,part.length)
  await pasteAt(p,source.length)
  assert.equal(await p.evaluate(()=>window.note.text()),source+part)
  await p.getByRole('tab',{name:'乙'}).click()
  await pasteAt(p,0)
  await dirty(p)
  assert.equal(await p.evaluate(()=>window.note.text()),part.replace('[正文][r]','[正文](文件.md)'))
  assert.deepEqual(await p.evaluate(()=>window.warnings),[])
  await p.keyboard.press('Control+z')
  // Text from another application has no in-process clipboard provenance.
  await p.evaluate(text=>{
    window.clip=new DataTransfer()
    window.clip.setData('text/plain',text)
  },part)
  await pasteAt(p,0)
  assert.equal(await p.evaluate(()=>window.note.text()),part)
})

test('ambiguous definitions or a failed image copy fall back to the original reference, never its expansion',async t=>{
  const part='![图][id]', first=part+'\n\n[id]: 原图.png'
  const {p}=await writing(t,{text:first+'\n[ID]: 重名.png'})
  await p.evaluate(()=>{window.pasteFrom=async(_source,text)=>{window.received=text;throw new Error('图片不存在')}})
  await copyRange(p,0,part.length)
  await p.getByRole('tab',{name:'乙'}).click()
  await pasteAt(p,0)
  assert.equal(await p.evaluate(()=>window.note.text()),part)
  assert.equal(await p.evaluate(()=>window.received),undefined)
  assert.match(await p.evaluate(()=>window.warnings[0]),/按原文粘贴.*定义/)
  await p.keyboard.press('Control+z')
  await p.getByRole('tab',{name:'甲'}).click()
  await p.evaluate(text=>window.note.reload(text),first)
  await copyRange(p,0,part.length)
  await p.getByRole('tab',{name:'乙'}).click()
  await pasteAt(p,0)
  await dirty(p)
  assert.equal(await p.evaluate(()=>window.received),'![图](原图.png)')
  assert.equal(await p.evaluate(()=>window.note.text()),part)
  assert.match(await p.evaluate(()=>window.warnings[1]),/按原文粘贴.*图片不存在/)
})

test('cross-article copy and cut of a link inside code or math examples are literal',async t=>{
  const link='[说明](目录/说明.md)'
  const {p}=await writing(t)
  const examples=[
    '~~~md\n'+link+'\n~~~',
    '$$\n\n'+link+'\n\n$$',
    '示例：`'+link+'`',
    '示例：$x+'+link+'$',
    '    '+link,
    '$$\n'+link,
  ]
  await p.evaluate(()=>{window.pasteFrom=async()=>{throw new Error('不应调用路径处理')}})
  for (const example of examples) {
    await p.evaluate(text=>window.note.reload(text),example)
    const start=example.indexOf(link)
    await copyRange(p,start,start+link.length,example.startsWith('~~~')?'cut':'copy')
    await p.getByRole('tab',{name:'乙'}).click()
    await p.evaluate(()=>window.note.reload(''))
    await pasteAt(p,0)
    assert.equal(await p.evaluate(()=>window.note.text()),link,example)
    assert.deepEqual(await p.evaluate(()=>window.warnings),[])
    await p.getByRole('tab',{name:'甲'}).click()
  }
})

test('cross-article paste into a code or math span skips rebasing, even at the end of an unfinished fence',async t=>{
  const link='[说明](目录/说明.md)'
  const {p}=await writing(t,{text:link})
  await copyRange(p,0,link.length)
  await p.getByRole('tab',{name:'乙'}).click()
  await p.evaluate(()=>{window.pasteFrom=async()=>{throw new Error('不应调用路径处理')}})
  for (const [before,after] of [
    ['~~~python\n','\n~~~'],['$$\n','\n$$'],['`','`'],['$a+','$'],['~~~\n',''],['$$\n',''],
  ]) {
    await p.evaluate(text=>window.note.reload(text),before+after)
    await pasteAt(p,before.length)
    assert.equal(await p.evaluate(()=>window.note.text()),before+link+after,before)
    assert.deepEqual(await p.evaluate(()=>window.warnings),[],before)
  }
})

test('a missing image leaves an undoable paste of the original Markdown, with a path warning',async t=>{
  const text='一段话。\n\n![缺图](缺失.png)\n\n参见[说明](原文.md)。'
  const {p}=await writing(t,{text},{text:'前文 选区 后文'})
  await copyRange(p,0,text.length)
  await p.getByRole('tab',{name:'乙'}).click()
  await p.evaluate(()=>{window.pasteFrom=async()=>{throw new Error('图片不存在')}})
  await pasteAt(p,3,5)
  await dirty(p)
  assert.equal(await p.evaluate(()=>window.note.text()),'前文 '+text+' 后文')
  assert.match(await p.evaluate(()=>window.warnings[0]),/原文粘贴.*路径.*图片不存在/)
  await p.keyboard.press('Control+z')
  assert.equal(await p.evaluate(()=>window.note.text()),'前文 选区 后文')
})

test('a delayed paste failure never inserts fallback text at a changed cursor or in an inactive tab',async t=>{
  const text='![缺图](缺失.png)'
  const {p}=await writing(t,{text},{text:'目标'})
  await copyRange(p,0,text.length)
  await p.getByRole('tab',{name:'乙'}).click()
  await p.evaluate(()=>{window.pasteFrom=()=>new Promise((_,fail)=>{window.rejectPaste=()=>fail('图片不存在')})})
  await pasteAt(p,0)
  await p.evaluate(()=>{
    window.note.jump(1,2)
    window.rejectPaste()
  })
  assert.equal(await p.evaluate(()=>window.note.text()),'目标')
  assert.match(await p.evaluate(()=>window.warnings[0]),/请重新插入/)
  await pasteAt(p,1)
  await p.getByRole('tab',{name:'甲'}).click()
  await p.evaluate(()=>window.rejectPaste())
  await p.getByRole('tab',{name:'乙'}).click()
  assert.equal(await p.evaluate(()=>window.note.text()),'目标')
  assert.equal(await p.evaluate(()=>window.warnings.length),2)
})

test('local BMP images render with the MIME type supplied by the file reader',async t=>{
  const {p}=await writing(t,{text:'图示\n\n![位图](甲.assets/图.bmp)'})
  await p.waitForFunction(()=>document.querySelector('.mc-image img')?.naturalWidth===1)
  assert.match(await p.locator('.mc-image img').getAttribute('src'),/^data:image\/bmp;base64,/)
})

test('untrusted HTML and remote images do not execute or request external content',async t=>{
  const {p}=await writing(t,{text:'文字\n\n![图片](https://example.invalid/pic.gif)\n\n<img src=x onerror="window.injected=true">\n\n![本地](<目录/自己的 图.png>)'})
  await p.waitForFunction(()=>document.querySelector('.mc-image img')?.naturalWidth===1)
  assert.deepEqual(await p.evaluate(()=>window.images),['目录/自己的 图.png'])
  assert.equal(await p.evaluate(()=>window.injected),undefined)
  await p.evaluate(()=>window.note.refreshImages())
  await p.waitForFunction(()=>window.images.length===2)
})
