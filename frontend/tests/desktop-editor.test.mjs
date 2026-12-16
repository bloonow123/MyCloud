import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import test from 'node:test'
import { workspace } from './desktop-browser.mjs'

const image='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+yD9sAAAAASUVORK5CYII='
const filename=createHash('sha256').update(image,'base64').digest('hex')+'.png'
const content=p=>p.locator('.cm-content:visible')
const clean=p=>p.locator('.status').filter({hasText:'已保存到本机'}).waitFor()
const draft=p=>p.locator('.status').filter({hasText:'草稿已保留'}).waitFor()

// Only the read/save boundary is simulated. Drafts live in the page's real
// IndexedDB, and a reload must receive exactly what Ctrl+S sent to the core.
async function writing(t, first={}, second={}) {
  const {p,click}=await workspace(t)
  await p.setViewportSize({width:1360,height:960})
  const notes={
    a:{id:'a',revision:1,text:'',assets:[],...first},
    b:{id:'b',revision:1,text:'',assets:[],...second},
  }
  await p.exposeFunction('noteIPC',(cmd,args)=>{
    if(cmd==='read_note') return notes[args.id]
    const {library,id,base,text,assets,requestId}=args.request
    const revision=base+1
    notes[id]={id,revision,text,assets}
    return {library,id,revision,requestId}
  })
  async function open(){
    await p.evaluate(()=>{
      const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
      ipc.invoke=(cmd,args)=>cmd==='read_note'||cmd==='save_note' ? window.noteIPC(cmd,args) : invoke(cmd,args)
    })
    await click('新建知识库')
    await content(p).waitFor()
  }
  await open()
  return {p,click,notes,reload:async()=>{await p.reload(); await open()}}
}

async function type(p,text){
  await content(p).press('Control+End')
  await p.keyboard.insertText(text)
}

async function saveCurrent(p){
  await content(p).press('Control+s')
  await clean(p)
}

test('desktop: editing a long note preserves the other tab’s position and untouched Markdown',async t=>{
  const first={assets:[{name:filename,data:image}],text:'# 标题\n\n说明\n\n![图](assets/'+filename+')\n\n'+
    '| 十进制整数 | 数值 |\n| --- | --- |\n| 甲 | 1 |\n\n$$\n\\Delta = 2\n$$\n'}
  const long='长文正文\n'.repeat(10000)+'末段'
  const {p,click,notes}=await writing(t,first,{text:long})
  await p.locator('.mc-image img').waitFor()
  await p.locator('.mc-displaymath .katex').waitFor()
  await p.locator('.mc-table td').first().click()
  assert.match(await content(p).innerText(),/[|] 十进制整数 /)
  await p.locator('.mc-displaymath').click()
  assert.match(await content(p).innerText(),/\\Delta = /)
  await p.locator('.mc-table').waitFor()
  const position=await p.locator('.stat').innerText()
  await click('展开：甲')
  await click('乙')
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  assert.equal(await content(p).count(),1)
  await content(p).press('Control+End')
  await p.locator('.stat').filter({hasText:'第 10001 行'}).waitFor()
  await click('源码')
  await click('即时编辑')
  await type(p,'只有最后一行改变。')
  await saveCurrent(p)
  assert.equal(notes.b.text,long+'只有最后一行改变。')
  await p.getByRole('tab',{name:'甲'}).click()
  assert.equal(await p.locator('.stat').innerText(),position)
  assert.deepEqual(notes.a,{id:'a',revision:1,...first})
})

test('desktop: Chinese composition, undo, redo, manual save and reload',async t=>{
  const {p,notes,reload}=await writing(t)
  const cdp=await p.context().newCDPSession(p)
  await content(p).click()
  for(const text of ['you','youxiao','有效']) {
    await cdp.send('Input.imeSetComposition',{text,selectionStart:text.length,selectionEnd:text.length})
  }
  await cdp.send('Input.insertText',{text:'有效精度'})
  await draft(p)
  assert.equal(notes.a.text,'')
  assert.equal(await content(p).innerText(),'有效精度')
  await p.keyboard.press('Control+z')
  await clean(p)
  await p.keyboard.press('Control+Shift+z')
  await draft(p)
  await saveCurrent(p)
  await reload()
  await clean(p)
  assert.equal(await content(p).innerText(),'有效精度')
})

test('desktop: formatting starts after the marker and switching mode preserves it',async t=>{
  const {p,click,notes}=await writing(t)
  await click('一级标题')
  await p.keyboard.insertText('标题')
  await p.keyboard.press('Enter')
  await p.keyboard.press('Enter')
  await click('列表')
  await p.keyboard.insertText('列表项')
  await p.keyboard.press('Control+/')
  await p.locator('.cm-editor.raw').waitFor()
  await p.keyboard.press('Control+/')
  await p.locator('.cm-live').waitFor()
  await saveCurrent(p)
  assert.equal(notes.a.text,'# 标题\n\n- 列表项')
})

test('desktop: pasted image survives a draft reload and is only published on save',async t=>{
  const {p,click,notes,reload}=await writing(t)
  await content(p).evaluate((el,base64)=>{
    const data=new DataTransfer()
    data.items.add(new File([Uint8Array.from(atob(base64), c=>c.charCodeAt(0))],'图.png',{type:'image/png'}))
    el.dispatchEvent(new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true}))
  },image)
  await draft(p)
  await p.locator('.mc-image img').waitFor()
  assert.equal(notes.a.text,'')
  await reload()
  await click('恢复草稿')
  // The original empty buffer had its caret on line one. Leave that line
  // so live editing shows the image instead of its Markdown source.
  await content(p).press('Control+End')
  await p.waitForFunction(()=>document.querySelector('.mc-image img')?.naturalWidth===1)
  await click('保存')
  await clean(p)
  assert.equal(notes.a.text,'![图](assets/'+filename+')\n\n')
  assert.deepEqual(notes.a.assets,[{name:filename,data:image}])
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
  assert.equal(Math.round(first.y-eighth.y),32)
  assert.equal(Math.round(third.y-second.y),44)
  assert.equal(Math.round((second.y-first.y)/3),44)
  await p.mouse.click(second.x,(second.y+third.y)/2)
  assert.ok([15,17].includes((await caret(p))[0]))

  await click('源码')
  await content(p).press('Control+Home')
  for(let i=0;i<9;i++) await p.keyboard.press('ArrowDown')
  assert.deepEqual(await caret(p),[10,1])
  await click('即时编辑')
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

test('desktop live Enter is undoable; source, code and list keep their own newline rules',async t=>{
  const {p,click,notes}=await writing(t)
  await type(p,'正文')
  await content(p).press('Enter')
  await content(p).press('Control+z')
  assert.equal(await content(p).innerText(),'正文')
  await click('源码')
  await content(p).press('Enter')
  await p.keyboard.insertText('同一段\n\n~~~js\n代码\n\n\n\n~~~\n\n- 甲')
  await click('即时编辑')
  assert.equal(await content(p).locator('.mc-code').count(),6)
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
