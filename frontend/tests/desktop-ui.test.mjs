import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import test from 'node:test'
import { workspace } from './desktop-browser.mjs'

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

test('desktop: repeated links share a registered image read without uploading the bytes again',async t=>{
  const {p,click}=await workspace(t)
  const data=await p.evaluate(()=>{
    const canvas=document.createElement('canvas')
    canvas.width=canvas.height=1
    return canvas.toDataURL().split(',')[1]
  })
  const name=createHash('sha256').update(data,'base64').digest('hex')+'.png'
  await p.evaluate(({name,data})=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    window.imageReads=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='image'){
        window.imageReads.push(args.args.name)
        if(args.args.name!==name) throw new Error('未登记')
        return {library:args.library,data}
      }
      if(cmd==='save_note'){
        const {library,id,requestId,base,assets}=args.request
        window.sentAssets=assets
        return {library,id,requestId,revision:base+1}
      }
      return invoke(cmd,args)
    }
  },{name,data})
  await click('新建知识库')
  const editor=p.locator('.cm-content:visible')
  await editor.press('Control+End')
  const mark='![图](assets/'+name+')'
  await p.keyboard.insertText('\n\n'+mark+'\n\n'+mark+'\n\n尾行')
  await p.waitForFunction(()=>{
    const images=document.querySelectorAll('.mc-image img[alt="图"]')
    return images.length===2 && [...images].every(img=>img.naturalWidth===1)
  })
  assert.deepEqual(await p.evaluate(()=>window.imageReads),[name])
  await editor.press('Control+s')
  await p.locator('.stat').filter({hasText:'修订 2'}).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.sentAssets),[])
  assert.equal(await editor.locator('img[alt="图"]').count(),2)
  await p.keyboard.insertText('\n\n![失效](assets/'+'f'.repeat(64)+'.png)\n\n末行')
  await editor.locator('.mc-invalid').filter({hasText:'![失效]'}).waitFor()
})

test('desktop: a registered anchor changes sync status even when clipboard access fails',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='vault') return {status:{enabled:true,automatic:false,base:'abc'}}
      if(cmd==='knowledge' && args.op==='anchors') return {...args.args,library:args.library,revision:1,state:'ok'}
      return invoke(cmd,args)
    }
    Object.defineProperty(navigator,'clipboard',{value:{writeText:async text=>{
      if(text.includes('#mc-')) throw new Error('剪贴板不可用')
    }}})
  })
  await click('新建知识库')
  const badge=p.getByLabel('查看整库同步状态')
  await badge.filter({hasText:'已同步'}).waitFor()
  await click('复制引用')
  await p.getByLabel('引用范围').selectOption('page')
  await click('复制入口')
  await p.getByText('已复制引用',{exact:true}).waitFor()
  assert.match(await badge.innerText(),/已同步/)
  await click('复制引用')
  await p.getByLabel('起始行').fill('1')
  await p.getByLabel('结束行').fill('1')
  await click('复制入口')
  assert.match(await p.getByLabel('请手动复制以下入口').inputValue(),/a\.md#mc-[a-f0-9]{32}/)
  await p.keyboard.press('Escape')
  assert.match(await badge.innerText(),/待同步/)
})

test('desktop: unreadable selected image warns without modifying the draft',async t=>{
  const {p,click}=await workspace(t)
  await click('新建知识库')
  const editor=p.locator('.cm-content:visible')
  const original=await editor.innerText()
  await p.evaluate(()=>{File.prototype.arrayBuffer=async()=>{throw new Error('设备已移除')}})
  await p.locator('.writing input[type=file]').setInputFiles({name:'图.png',mimeType:'image/png',buffer:Buffer.from([1])})
  await p.getByText(/读取图片失败/).waitFor()
  assert.equal(await editor.innerText(),original)
  assert.match(await p.locator('.status').innerText(),/已保存到本机/)
})

test('desktop: lost receipt and further typing survive reload without republishing the first save',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    ipc.invoke=(cmd,args)=>{
      if(cmd!=='save_note') return invoke(cmd,args)
      window.accepted=args.request
      return new Promise((_,reject)=>{window.disconnect=()=>reject(new Error('回执中断'))})
    }
  })
  await click('打开知识库')
  const editor=p.locator('.cm-content:visible')
  await editor.press('Control+a')
  await p.keyboard.insertText('已经提交')
  await editor.press('Control+s')
  await p.waitForFunction(()=>!!window.accepted)
  await p.keyboard.insertText('，继续写')
  const accepted=await p.evaluate(()=>{window.disconnect(); return window.accepted})
  await p.getByRole('button',{name:'核对保存'}).waitFor()
  assert.equal(accepted.text,'已经提交')

  await p.reload()
  await p.evaluate(accepted=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    window.requests=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='read_note') return {id:accepted.id,text:accepted.text,revision:2,assets:[]}
      if(cmd!=='lookup_save' && cmd!=='save_note') return invoke(cmd,args)
      window.requests.push([cmd,args.request])
      const {library,id,requestId,base}=cmd==='lookup_save' ? accepted : args.request
      return {library,id,requestId,revision:base+1}
    }
  },accepted)
  await click('打开知识库')
  assert.equal(await p.locator('.drafts pre').innerText(),'已经提交，继续写')
  await click('恢复草稿')
  await p.locator('.status').filter({hasText:'草稿已保留'}).waitFor()
  assert.equal(await editor.innerText(),'已经提交，继续写')
  assert.deepEqual(await p.evaluate(()=>window.requests),[['lookup_save',accepted]])
  await editor.press('Control+s')
  await p.locator('.stat').filter({hasText:'修订 3'}).waitFor()
  const requests=await p.evaluate(()=>window.requests)
  assert.deepEqual(requests.map(([cmd])=>cmd),['lookup_save','save_note'])
  const next=requests[1][1]
  assert.notEqual(next.requestId,accepted.requestId)
  assert.equal(next.base,2)
  assert.equal(next.text,'已经提交，继续写')
})

test('desktop: stale search results cannot replace the latest hit or the original unsaved tab',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='recent') return {library:args.library,results:[]}
      if(cmd!=='knowledge' || args.op!=='search') return invoke(cmd,args)
      const old=args.args.q==='标题'
      if(old) await new Promise(resolve=>{window.finishOld=resolve})
      const hit=old ? {id:'a',title:'甲',line:1} : {id:'b',title:'乙',line:3}
      return {library:args.library,next:null,results:[{...hit,revision:1,snippet:args.args.q}]}
    }
  })
  await click('打开知识库')
  const editor=p.locator('.cm-content:visible')
  await editor.press('Control+End')
  await p.keyboard.insertText('未保存')
  await editor.press('Control+p')
  const search=p.getByRole('combobox',{name:'搜索页面标题、章节或正文'})
  await search.fill('标题')
  await p.waitForFunction(()=>!!window.finishOld)
  await search.fill('原文')
  await p.locator('#matches .search-hit[data-id=b]').waitFor()
  await p.evaluate(()=>{window.finishOld(); return new Promise(requestAnimationFrame)})
  assert.equal(await p.getByRole('option').getAttribute('data-id'),'b')
  await search.press('Enter')
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  assert.equal(await editor.locator('.lookup-match').innerText(),'原文')
  await p.keyboard.press('Alt+ArrowLeft')
  await p.getByRole('tab',{name:'甲',selected:true}).waitFor()
  await p.locator('.status').filter({hasText:'草稿已保留'}).waitFor()
  await p.keyboard.insertText('！')
  assert.match(await editor.innerText(),/原文未保存！$/)
})
