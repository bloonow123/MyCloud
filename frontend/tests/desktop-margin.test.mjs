import assert from 'node:assert/strict'
import test from 'node:test'
import { workspace } from './desktop-browser.mjs'

test('desktop: a blank library waits for the first explicit page creation',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    const pages=[], library='test'
    window.calls=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='select_library'){
        window.calls.push(args.action)
        return {id:library,name:'空库',treeVersion:1,pages:[]}
      }
      if(cmd==='change_tree'){
        const {action,title,parent,requestId,base}=args.request
        window.calls.push([action,title,parent])
        pages.push({id:'first',title,parent,position:1,revision:1})
        return {library,action,requestId,id:'first',treeVersion:base+1}
      }
      if(cmd==='read_tree') return {library,treeVersion:1+pages.length,notes:[...pages]}
      if(cmd==='read_note'){
        window.calls.push(args.id)
        return {id:args.id,revision:1,text:'',assets:[]}
      }
      if(cmd==='knowledge' && args.op==='points.list') return {library,version:1,points:[],redirects:{},detached:[]}
      return invoke(cmd,args)
    }
  })
  assert.equal(await p.getByRole('button',{name:/示例/}).count(),0)
  await click('新建知识库')
  const first=p.getByRole('button',{name:'新建第一个页面'})
  await first.waitFor()
  assert.equal(await p.getByRole('tab').count(),0)
  assert.equal(await p.locator('.node').count(),0)
  assert.deepEqual(await p.evaluate(()=>window.calls),['create'])
  await first.click()
  await p.getByLabel('页面标题',{exact:true}).fill('数学')
  await click('创建')
  await p.getByRole('tab',{name:'数学',selected:true}).waitFor()
  await p.getByText('暂无知识点').waitFor()
  assert.deepEqual(await p.evaluate(()=>window.calls),['create',['create','数学',null],'first'])
})

async function article(t) {
  const {p,click}=await workspace(t)
  await p.setViewportSize({width:1160,height:860})
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    const text=['# 概述','','定义'.repeat(55),'','共同原文','','举例','',
      '| 变量 | 数值 |','| --- | --- |','| x | 1 |','','总结'].join('\n')
    const point=(name,start,end,state='ok')=>({
      id:name,name,description:'',references:[],visits:null,
      binding:{note:'a',title:'甲',kind:'range',revision:1,anchor:name,start,end,state},
    })
    const points=[point('示例',4,7),point('定义域',2,5),point('数据',8,11),point('失效',12,13,'unresolved')]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='read_note' && args.id==='a') return {id:'a',revision:1,text,assets:[]}
      if(cmd==='knowledge' && args.op==='points.list') {
        const reply=await invoke(cmd,args)
        return {...reply,points:[...points,...reply.points]}
      }
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  const list=p.locator('.page-points')
  const margin=p.locator('.mc-knowledge-margin:visible')
  await margin.locator('span[title="定义域"]').first().waitFor()
  return {p,click,list,margin}
}

test('desktop: live source numbers align with wrapped rows and tables, blending only overlapping knowledge',async t=>{
  const {p,click,list,margin}=await article(t)
  const outline=p.getByRole('button',{name:'本篇大纲'})
  const knowledge=p.getByRole('button',{name:'本篇知识点'})
  assert.ok((await outline.boundingBox()).y<(await knowledge.boundingBox()).y)
  assert.deepEqual(await list.locator('button span').allTextContents(),['定义域','示例','数据','失效'])
  assert.ok(await list.getByRole('button',{name:/失效.*待定位/}).isDisabled())
  await outline.click()
  assert.ok(await list.isVisible())
  await knowledge.click()
  await outline.click()
  assert.ok(!await list.isVisible())
  await p.getByRole('button',{name:'概述'}).waitFor()
  await knowledge.click()

  await p.locator('.mc-table').waitFor()
  const numbers=await margin.locator('span').allTextContents()
  assert.deepEqual(numbers.filter(Boolean),['1','3','5','7','9','13'])
  const number=n=>margin.getByText(String(n),{exact:true})
  assert.equal(await number(13).getAttribute('title'),null)
  const ink=n=>number(n).evaluate(el=>getComputedStyle(el).backgroundImage)
  const first=await ink(3),second=await ink(7)
  assert.notEqual(first,second)
  assert.equal(await ink(5),first+', '+second)
  assert.equal(await number(5).getAttribute('title'),'定义域、示例')
  const paragraph=p.locator('.cm-line').filter({hasText:'定义'})
  const wrapped=await paragraph.boundingBox()
  assert.ok(wrapped.height>(await number(5).boundingBox()).height*1.5)
  assert.ok(Math.abs((await number(3).boundingBox()).height-wrapped.height)<2)
  // Measure the digits themselves, not just CodeMirror's full-height wrapper.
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
    const digit=await number(3).evaluate(firstCenter)
    assert.ok(Math.abs(digit-firstLine)<2,`first line at ${firstLine}, number at ${digit}`)
  }
  await checkFirstLine()
  for (const n of [1,5,9]) {
    const offset=await number(n).evaluate(el=>{
      const text=document.createRange()
      text.selectNodeContents(el)
      const digit=text.getBoundingClientRect(), row=el.getBoundingClientRect()
      return digit.y+digit.height/2-(row.y+row.height/2)
    })
    assert.ok(Math.abs(offset)<1,`line ${n} is off center by ${offset}px`)
  }

  await list.getByRole('button',{name:/数据/}).click()
  await number(10).waitFor()
  assert.equal(await number(10).getAttribute('title'),'数据')
  await list.getByRole('button',{name:/示例/}).click()
  await p.locator('.stat').filter({hasText:'第 5 行'}).waitFor()
  assert.equal(await list.locator('.here').count(),2)
  await click('源码')
  await margin.waitFor({state:'hidden'})
  await p.locator('.raw .cm-lineNumbers').getByText('10',{exact:true}).waitFor()
  await click('即时编辑')
  await number(9).waitFor()
  assert.equal(await number(9).getAttribute('title'),'数据')
  await checkFirstLine()
  await click('排版设置')
  await p.getByRole('spinbutton',{name:'正文字号',exact:true}).fill('14')
  await p.getByRole('spinbutton',{name:'正文行高',exact:true}).fill('1.2')
  await click('应用')
  await p.getByRole('dialog',{name:'排版设置'}).waitFor({state:'hidden'})
  await checkFirstLine()
})

test('desktop: unsaved edits, tab changes and undo preserve the correct knowledge positions',async t=>{
  const {p,click,list,margin}=await article(t)
  const overlap=margin.locator('span[title="定义域、示例"]')
  const editor=p.locator('.cm-content:visible')
  await editor.press('Control+Home')
  await p.keyboard.insertText('序言\n\n')
  await overlap.filter({hasText:'7'}).waitFor()
  await list.getByText('5–7',{exact:true}).waitFor()
  await click('展开：甲')
  await click('乙')
  await list.getByText('精度').waitFor()
  assert.deepEqual(await list.locator('button span').allTextContents(),['精度'])
  assert.equal(await overlap.count(),0)
  await p.getByRole('tab',{name:'甲'}).click()
  await overlap.filter({hasText:'7'}).waitFor()
  await editor.press('Control+z')
  await overlap.filter({hasText:'5'}).waitFor()
  await list.getByText('3–5',{exact:true}).waitFor()
})
