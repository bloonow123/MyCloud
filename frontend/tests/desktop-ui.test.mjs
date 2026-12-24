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
  await p.getByRole('button',{name:'云端同步',pressed:true}).waitFor()
  await p.keyboard.press('Escape')
  await click('打开知识库')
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
  await click('打开知识库')
  await click('知识云图')
  await click('查看知识点：精度')
  await p.locator('.details .snippet p').filter({hasText:'原文'}).waitFor()
  assert.equal(await p.getByRole('group',{name:'云图层级'}).getByRole('button',{pressed:true}).innerText(),'知识')
  assert.equal(await p.getByRole('button',{name:'摘录',exact:true}).count(),0)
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

test('desktop: the knowledge layer previews only the selected verified binding, ignoring late excerpts',async t=>{
  const {p,click}=await workspace(t)
  await p.setViewportSize({width:1360,height:850})
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    window.excerptReads=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='points.list') {
        const data=await invoke(cmd,args)
        const [point]=data.points
        return {...data,points:[point,{...point,id:'slow',name:'慢响应'},
          {...point,id:'stale',name:'过期原文'},{...point,id:'grey',name:'疑问',binding:null}]}
      }
      if(cmd==='knowledge' && args.op==='points.excerpt') {
        const {id}=args.args
        window.excerptReads.push(id)
        const data=await invoke(cmd,args)
        if(id==='slow') return new Promise(resolve=>{
          window.finishExcerpt=()=>resolve({...data,id,text:'不应出现的迟到内容'})
        })
        if(id==='stale') return {...data,id,revision:2,text:'不应出现的新版本'}
        return data
      }
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await click('知识云图')
  await click('查看知识点：慢响应')
  await p.waitForFunction(()=>!!window.finishExcerpt)
  await click('查看知识点：精度')
  const snippet=p.locator('.details .snippet p')
  await snippet.filter({hasText:'原文'}).waitFor()
  await p.evaluate(()=>window.finishExcerpt())
  assert.equal(await snippet.innerText(),'原文')
  await click('方向')
  await snippet.waitFor({state:'detached'})
  await click('知识')
  await snippet.filter({hasText:'原文'}).waitFor()
  await click('查看知识点：过期原文')
  await snippet.filter({hasText:'无法核实当前摘录'}).waitFor()
  await click('查看知识点：疑问')
  await p.locator('.details').getByText(/暂无原文，可在编辑时绑定/).waitFor()
  assert.equal(await snippet.count(),0)
  assert.ok(!await p.evaluate(()=>window.excerptReads.includes('grey')))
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
  await click('打开知识库')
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
      if(cmd==='knowledge' && args.op==='anchors'){
        window.registered=(window.registered || 0)+1
        return {...args.args,library:args.library,revision:1,state:'ok'}
      }
      return invoke(cmd,args)
    }
    Object.defineProperty(navigator,'clipboard',{value:{writeText:async text=>{
      if(text.includes('#mc-')) throw new Error('剪贴板不可用')
    }}})
  })
  await click('打开知识库')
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
  await click('复制入口')
  assert.equal(await p.evaluate(()=>window.registered),1)
  await p.keyboard.press('Escape')
  assert.match(await badge.innerText(),/待同步/)
})

test('desktop: unreadable selected image warns without modifying the draft',async t=>{
  const {p,click}=await workspace(t)
  await click('打开知识库')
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

test('desktop: a lost save confirmed on tab reopen invalidates sync and refreshes knowledge before exit',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    window.calls=[]
    let saved,confirmed=false
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='vault'){
        window.calls.push(args.request.action)
        return {status:{enabled:true,automatic:false,upload:'exit',base:'A'}}
      }
      if(cmd==='save_note'){
        saved=args.request
        window.calls.push('save')
        throw new Error('回执中断')
      }
      if(cmd==='lookup_save'){
        window.calls.push('lookup')
        confirmed=true
        const {library,id,requestId,base}=saved
        return {library,id,requestId,revision:base+1}
      }
      if(cmd==='read_note' && saved) return {id:saved.id,text:saved.text,revision:2,assets:[]}
      if(cmd==='knowledge' && args.op==='points.list' && confirmed) window.calls.push('points')
      if(cmd==='plugin:window|destroy') return window.calls.push('destroy')
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  const badge=p.getByLabel('查看整库同步状态')
  await badge.filter({hasText:'已同步'}).waitFor()
  const editor=p.locator('.cm-content:visible')
  await editor.press('Control+End')
  await p.keyboard.insertText('已落盘')
  await editor.press('Control+s')
  await p.getByRole('button',{name:'核对保存'}).waitFor()
  assert.doesNotMatch(await badge.innerText(),/已同步/)
  await click('关闭：甲')
  await click('保留草稿')
  await p.locator('.node').getByText('甲',{exact:true}).click()
  await p.locator('.stat').filter({hasText:'修订 2'}).waitFor()
  await badge.filter({hasText:'待同步'}).waitFor()
  await p.evaluate(()=>window.requestClose())
  await p.waitForFunction(()=>window.calls.includes('destroy'))
  assert.deepEqual(await p.evaluate(()=>window.calls),['status','check','save','lookup','points','sync','destroy'])
})

for (const scope of ['points','tree']) {
  test('desktop: a lost '+scope+' receipt invalidates sync without replaying the write on departure',async t=>{
    const {p,click}=await workspace(t)
    await p.evaluate(()=>{
      const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
      window.calls=[]
      ipc.invoke=async(cmd,args)=>{
        if(cmd==='vault'){
          window.calls.push(args.request.library+':'+args.request.action)
          return {status:{enabled:true,automatic:false,upload:'exit',base:'A'}}
        }
        if(cmd==='read_note') return {id:args.id,text:'原文',assets:[],revision:1}
        if(cmd==='change_tree' || (cmd==='knowledge' && args.op==='points.change')){
          window.accepted=args.request ?? args.args
          window.calls.push(window.accepted.action)
          throw new Error('回执中断')
        }
        if(cmd==='plugin:window|destroy') return window.calls.push('destroy')
        return invoke(cmd,args)
      }
    })
    await click('打开知识库')
    const badge=p.getByLabel('查看整库同步状态')
    await badge.filter({hasText:'已同步'}).waitFor()
    if(scope==='points'){
      await p.locator('.tools').getByRole('button',{name:'收为知识点'}).click()
      await click('保存知识点')
      await p.getByRole('alert').filter({hasText:'知识点变更待核对'}).waitFor()
    }else{
      await click('新建页面')
      await p.getByRole('textbox',{name:'页面标题'}).fill('新页面')
      await click('创建')
      await p.getByRole('button',{name:'核对变更',disabled:false}).waitFor()
    }
    assert.match(await badge.innerText(),/尚未核对/)
    if(scope==='points'){
      await p.evaluate(()=>window.requestClose())
      await p.waitForFunction(()=>window.calls.includes('destroy'))
      assert.deepEqual(await p.evaluate(()=>window.calls),['test:status','test:check','put','test:sync','destroy'])
    }else{
      await p.getByRole('button',{name:/切换知识库/}).click()
      await p.getByRole('button',{name:'打开知识库'}).waitFor()
      assert.deepEqual(await p.evaluate(()=>window.calls),['test:status','test:check','create','test:sync'])
    }
    const key='mycloud:desktop:'+scope+':test'
    assert.equal(await p.evaluate(k=>JSON.parse(localStorage.getItem(k)).command.requestId===window.accepted.requestId,key),true)
  })
}

test('desktop: retrying a pending save keeps a restored empty draft and its deletion trace',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    const note={id:'a',text:'',revision:1,assets:[]}
    window.writes=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='read_note') return {...note}
      if(cmd==='lookup_save') return null
      if(cmd!=='save_note') return invoke(cmd,args)
      window.writes.push(args.request)
      if(window.writes.length===1) throw new Error('回执中断')
      const {library,id,requestId,text,base}=args.request
      Object.assign(note,{text,revision:base+1})
      return {library,id,requestId,revision:note.revision}
    }
  })
  await click('打开知识库')
  const editor=p.locator('.cm-content:visible')
  await editor.press('A')
  await editor.press('Control+s')
  await p.getByRole('button',{name:'核对保存'}).waitFor()
  await editor.press('Backspace')
  await click('关闭：甲')
  await click('保留草稿')
  await p.locator('.node').getByText('甲',{exact:true}).click()
  await click('恢复草稿')
  await click('重试原保存')
  await p.locator('.stat').filter({hasText:'修订 2'}).waitFor()
  await p.locator('.status').filter({hasText:'草稿已保留'}).waitFor()
  await editor.locator('.cm-placeholder').waitFor()
  await editor.press('Control+s')
  await p.locator('.stat').filter({hasText:'修订 3'}).waitFor()
  const [first,retry,cleared]=await p.evaluate(()=>window.writes)
  assert.equal(first.text,'A')
  assert.deepEqual(retry,first)
  assert.equal(cleared.base,2)
  assert.equal(cleared.text,'')
  assert.deepEqual(cleared.edits,[{from:0,to:1,insert:''}])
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
      return {library:args.library,next:null,partial:!old,results:[{...hit,revision:1,snippet:args.args.q}]}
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
  await p.getByText(/短词只搜索了部分正文/).waitFor()
  await search.press('Enter')
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  assert.equal(await editor.locator('.lookup-match').innerText(),'原文')
  await p.keyboard.press('Alt+ArrowLeft')
  await p.getByRole('tab',{name:'甲',selected:true}).waitFor()
  await p.locator('.status').filter({hasText:'草稿已保留'}).waitFor()
  await p.keyboard.insertText('！')
  assert.match(await editor.innerText(),/原文未保存！$/)
})

async function dragWorkspace(t,pages) {
  const {p,click}=await workspace(t,{extraPage:true})
  await p.evaluate(pages=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    let version=1
    window.moves=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='select_library') return {id:'test',name:'样例库',pages:structuredClone(pages),treeVersion:version}
      if(cmd==='read_tree') return {library:'test',notes:structuredClone(pages),treeVersion:version}
      if(cmd==='change_tree' && args.request.action==='move'){
        const {id,parent,before,base,requestId,library}=args.request
        window.moves.push({id,parent,before})
        const moved=pages.find(item=>item.id===id)
        const rest=pages.filter(item=>item.id!==id)
        const siblings=rest.filter(item=>item.parent===parent)
        const others=rest.filter(item=>item.parent!==parent)
        const idx=before===null ? siblings.length : siblings.findIndex(item=>item.id===before)
        siblings.splice(idx<0 ? siblings.length : idx,0,{...moved,parent})
        pages=[...others,...siblings.map((item,i)=>({...item,position:i+1}))]
        version=base+1
        return {library,requestId,action:'move',id,treeVersion:version}
      }
      return invoke(cmd,args)
    }
  },pages)
  await click('打开知识库')
  return {p,click}
}

test('desktop: sidebar drag-and-drop reorders, reparents, returns to root, and cancels on Escape',async t=>{
  const {p,click}=await dragWorkspace(t,[
    {id:'a',title:'甲',parent:null,position:1,revision:1},
    {id:'b',title:'乙',parent:'a',position:1,revision:1},
    {id:'welcome',title:'示例',parent:null,position:2,revision:1},
  ])
  await click('展开：甲')

  async function dragTo(sourceId,targetId,ratio){
    const from=await p.locator(`.node[data-id="${sourceId}"] .page-link`).boundingBox()
    const to=await p.locator(`.node[data-id="${targetId}"]`).boundingBox()
    await p.mouse.move(from.x+from.width/2,from.y+from.height/2)
    await p.mouse.down()
    await p.mouse.move(to.x+to.width/2,to.y+to.height*ratio,{steps:8})
    await p.mouse.up()
  }

  // 1. Move 'welcome' before 'a'
  await dragTo('welcome','a',0.12)
  await p.waitForFunction(()=>window.moves.length===1)
  assert.deepEqual(await p.evaluate(()=>window.moves[0]),{id:'welcome',parent:null,before:'a'})

  // 2. Move 'welcome' inside 'a'
  await dragTo('welcome','a',0.5)
  await p.waitForFunction(()=>window.moves.length===2)
  assert.deepEqual(await p.evaluate(()=>window.moves[1]),{id:'welcome',parent:'a',before:null})

  // 3. Move 'welcome' to bottom of expanded 'a' -> inserts before first child 'b'
  await dragTo('welcome','a',0.88)
  await p.waitForFunction(()=>window.moves.length===3)
  assert.deepEqual(await p.evaluate(()=>window.moves[2]),{id:'welcome',parent:'a',before:'b'})

  // 4. Drag nested child 'b' to bottom root drop zone
  const fromB=await p.locator('.node[data-id="b"] .page-link').boundingBox()
  await p.mouse.move(fromB.x+fromB.width/2,fromB.y+fromB.height/2)
  await p.mouse.down()
  await p.mouse.move(fromB.x+fromB.width/2,fromB.y+fromB.height/2+12,{steps:4})
  const rootZone=await p.locator('.root-drop').boundingBox()
  await p.mouse.move(rootZone.x+rootZone.width/2,rootZone.y+rootZone.height/2,{steps:6})
  await p.mouse.up()
  await p.waitForFunction(()=>window.moves.length===4)
  assert.deepEqual(await p.evaluate(()=>window.moves[3]),{id:'b',parent:null,before:null})

  // 5. Dropping parent 'a' onto its own child 'welcome' is ignored
  await dragTo('a','welcome',0.5)
  assert.equal(await p.evaluate(()=>window.moves.length),4)

  // 6. Pressing Escape mid-drag cancels without emitting move
  const fromEsc=await p.locator('.node[data-id="b"] .page-link').boundingBox()
  const toA=await p.locator('.node[data-id="a"]').boundingBox()
  await p.mouse.move(fromEsc.x+fromEsc.width/2,fromEsc.y+fromEsc.height/2)
  await p.mouse.down()
  await p.mouse.move(toA.x+toA.width/2,toA.y+toA.height*0.12,{steps:6})
  await p.keyboard.press('Escape')
  await p.mouse.up()
  assert.equal(await p.evaluate(()=>window.moves.length),4)
})

test('desktop: sidebar wheel updates the drop hint and release target without moving the pointer',async t=>{
  const {p}=await dragWorkspace(t,Array.from({length:35},(_,i)=>({
    id:'note'+i,title:'笔记'+i,parent:null,position:i+1,revision:1,
  })))
  await p.setViewportSize({width:1210,height:806})
  const row=id=>p.locator(`.node[data-id="${id}"]`)
  const from=await row('note0').locator('.page-link').boundingBox()
  const first=await row('note4').boundingBox()
  const last=await row('note12').boundingBox()
  await p.mouse.move(from.x+40,from.y+from.height/2)
  await p.mouse.down()
  await p.mouse.move(first.x+65,first.y+first.height/2,{steps:8})
  await p.locator('.drop-inside[data-id="note4"]').waitFor()
  await p.mouse.wheel(0,last.y-first.y)
  await p.locator('.drop-inside[data-id="note12"]').waitFor()
  await p.mouse.up()
  await p.waitForFunction(()=>window.moves.length===1)
  assert.deepEqual(await p.evaluate(()=>window.moves[0]),{id:'note0',parent:'note12',before:null})
})

test('desktop: correct a rejected restore title without losing the selected parent',async t=>{
  const {p,click}=await workspace(t)
  await click('打开知识库')
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    const note={id:'t',title:'乙',parent:null,revision:2}
    window.restores=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='organize.trash') return {library:'test',treeVersion:1,notes:[note]}
      if(cmd==='change_tree' && args.request.action==='restore'){
        const {parent,title}=args.request
        window.restores.push({parent,title})
        if(title==='乙') throw {kind:'rejected',message:'同级页面重名'}
        return {library:'test',requestId:args.request.requestId,action:'restore',id:note.id,treeVersion:2}
      }
      if(cmd==='read_tree' && window.restores.length===2){
        const tree=await invoke(cmd,args)
        tree.notes.push({...note,...window.restores[1],revision:3})
        return {...tree,treeVersion:2}
      }
      return invoke(cmd,args)
    }
  })
  await click('回收站')
  await click('恢复：乙')
  await p.getByLabel('恢复到').selectOption('a')
  await click('确认恢复')
  await p.getByRole('alert').filter({hasText:'同级页面重名'}).waitFor()
  await p.getByRole('textbox',{name:'页面标题'}).fill('新标题')
  await click('确认恢复')
  await p.getByRole('dialog',{name:'恢复页面'}).waitFor({state:'hidden'})
  assert.deepEqual(await p.evaluate(()=>window.restores),[{parent:'a',title:'乙'},{parent:'a',title:'新标题'}])
})

test('desktop: a dirty buffer not yet in IndexedDB blocks clearing pictures from another page',async t=>{
  const {p,click}=await workspace(t)
  await click('打开知识库')
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    // Simulate a draft key which has not reached storage yet.
    const getKey=IDBObjectStore.prototype.getKey
    IDBObjectStore.prototype.getKey=function(){return getKey.call(this,['other','unrelated'])}
    const note={id:'t',title:'源页',parent:null,deletedAt:'2026-12-19 10:00:00.000',revision:2}
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='organize.trash') return {library:'test',treeVersion:1,notes:[note]}
      if(cmd==='knowledge' && args.op==='organize.purge') return {
        ...note,library:'test',treeVersion:1,token:'token',blocked:null,blockingPoints:[],backlinks:[],orphanAssets:1,
      }
      return invoke(cmd,args)
    }
  })
  await p.locator('.cm-content:visible').press('Control+End')
  await p.keyboard.insertText('![图](assets/'+'a'.repeat(64)+'.png)')
  await click('回收站')
  await click('彻底删除：源页')
  await p.getByRole('alert').filter({hasText:'「甲」仍有本机草稿'}).waitFor()
  assert.equal(await p.getByRole('button',{name:'确认彻底删除'}).count(),0)
})

test('desktop: trash permanent delete blocks on point dependency or local draft and purges clean item',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    let version=1
    let trash=[
      {id:'t1',title:'受阻页',parent:null,deletedAt:'2026-12-19 10:00:00.000',revision:2},
      {id:'t2',title:'可清页',parent:null,deletedAt:'2026-12-19 10:01:00.000',revision:3},
    ]
    window.orphanAssets=2
    window.purges=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='read_tree') return {library:'test',notes:[{id:'a',title:'甲',parent:null,position:1,revision:1},{id:'b',title:'乙',parent:'a',position:1,revision:1}],treeVersion:version}
      if(cmd==='knowledge' && args.op==='organize.trash') return {library:'test',treeVersion:version,notes:structuredClone(trash)}
      if(cmd==='knowledge' && args.op==='organize.purge'){
        if(args.args.id==='t1') return {
          library:'test',id:'t1',title:'受阻页',revision:2,deletedAt:'2026-12-19 10:00:00.000',
          treeVersion:version,token:'tok1',
          blocked:'仍有知识点依赖此页，请先在知识云图中调整其依据或归属后再彻底删除',
          blockingPoints:[{point:true,id:'n',title:'精度',anchor:null}],
          backlinks:[],orphanAssets:0,
        }
        return {
          library:'test',id:'t2',title:'可清页',revision:3,deletedAt:'2026-12-19 10:01:00.000',
          treeVersion:version,token:'tok2',blocked:null,blockingPoints:[],
          backlinks:[{id:'a',title:'甲',revision:1,line:0,anchor:null,embed:false}],orphanAssets:window.orphanAssets,
        }
      }
      if(cmd==='change_tree' && args.request.action==='purge'){
        window.purges.push(args.request)
        trash=trash.filter(item=>item.id!==args.request.id)
        version=args.request.base+1
        return {library:'test',requestId:args.request.requestId,action:'purge',id:args.request.id,treeVersion:version}
      }
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await click('回收站')
  await p.getByRole('button',{name:'彻底删除：受阻页'}).click()
  await p.getByRole('alert').filter({hasText:'仍有知识点依赖此页'}).waitFor()
  assert.equal(await p.getByRole('button',{name:'确认彻底删除'}).isDisabled(),true)
  await p.locator('dialog[open]').getByRole('button',{name:'回收站'}).click()

  const draft=(id,keep)=>p.evaluate(({id,keep})=>new Promise((resolve,reject)=>{
    const open=indexedDB.open('mycloud-desktop',1)
    open.onupgradeneeded=()=>open.result.createObjectStore('drafts')
    open.onsuccess=()=>{
      const tx=open.result.transaction('drafts','readwrite')
      const store=tx.objectStore('drafts'), key=['test',id]
      if(keep) store.put({id,revision:3,text:'![图](assets/'+'a'.repeat(64)+'.png)',assets:[]},key)
      else store.delete(key)
      tx.oncomplete=()=>{ open.result.close(); resolve() }
      tx.onerror=()=>reject(tx.error)
    }
    open.onerror=()=>reject(open.error)
  }),{id,keep})
  const alert=text=>p.getByRole('alert').filter({hasText:text}).waitFor()
  const preview=()=>p.getByRole('button',{name:'彻底删除：可清页'}).click()
  const back=()=>p.locator('dialog[open]').getByRole('button',{name:'回收站'}).click()
  await p.evaluate(()=>window.orphanAssets=0)
  await draft('t2',true)
  await preview()
  await alert('此页仍有本机草稿')
  await draft('t2',false)
  await draft('b',true)
  await click('重新核对')
  // A different draft does not block deleting a page without image cleanup.
  await p.getByRole('button',{name:'确认彻底删除'}).waitFor()
  await back()
  await p.evaluate(()=>window.orphanAssets=2)
  await preview()
  await alert('「乙」仍有本机草稿')
  await draft('b',false)
  await p.evaluate(()=>{
    window.getDraftKey=IDBObjectStore.prototype.getKey
    IDBObjectStore.prototype.getKey=()=>{throw new Error('storage unavailable')}
  })
  await click('重新核对')
  await alert('无法核实本机草稿')
  await p.evaluate(()=>IDBObjectStore.prototype.getKey=window.getDraftKey)
  await click('重新核对')
  await p.getByText(/2 张图片附件/).waitFor()
  // A retained draft that appeared after preview still blocks submission.
  await draft('b',true)
  await click('确认彻底删除')
  await alert('「乙」仍有本机草稿')
  assert.deepEqual(await p.evaluate(()=>window.purges),[])
  await draft('b',false)
  await click('重新核对')
  await p.getByText(/2 张图片附件/).waitFor()
  await p.getByText(/仍指向此页的活动页面 · 1/).waitFor()
  await click('确认彻底删除')
  await p.getByRole('button',{name:'彻底删除：受阻页'}).waitFor()
  assert.equal(await p.getByRole('button',{name:'彻底删除：可清页'}).count(),0)
  const purges=await p.evaluate(()=>window.purges)
  assert.equal(purges.length,1)
  assert.equal(purges[0].id,'t2')
  assert.equal(purges[0].revision,3)
  assert.equal(purges[0].token,'tok2')
})

test('desktop: empty islands come from the tree, even without knowledge points',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='points.list') return {library:'test',version:1,points:[],redirects:{},detached:[]}
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await p.locator('.node').filter({hasText:'甲'}).hover()
  await click('更多操作：甲')
  assert.equal(await p.locator('.page-menu').getByRole('button',{name:/母岛|子岛/}).count(),0)
  await p.keyboard.press('Escape')
  await click('知识云图')
  const canvas=p.locator('.map canvas')
  await canvas.waitFor()
  assert.equal(await p.locator('.empty-map').count(),0)
  const box=await canvas.boundingBox()
  await p.mouse.click(box.x+box.width/2,box.y+(box.height-44)/2)
  await p.locator('.details').getByText(/空岛/).waitFor()
  await click('打开对应页面')
  await p.getByRole('button',{name:'返回云图'}).waitFor()
})

async function captureWorkspace(t) {
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    let pointVersion=1
    const pages=[
      {id:'a',title:'甲',parent:null,position:1,revision:1},
      {id:'empty',title:'空白页',parent:null,position:2,revision:1},
    ]
    const texts={
      a:'# 导言\n\n第一段正文\n第二段正文  补充',
      empty:'',
    }
    const points=window.fixturePoints=[]
    window.pointWrites=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='select_library') return {id:'test',name:'样例库',pages:structuredClone(pages),treeVersion:1}
      if(cmd==='read_tree') return {library:'test',notes:structuredClone(pages),treeVersion:1}
      if(cmd==='read_note') return {id:args.id,text:texts[args.id],assets:[],revision:pages.find(n=>n.id===args.id).revision}
      if(cmd==='save_note'){
        const {library,id,requestId,base,text}=args.request
        texts[id]=text
        window.savedText=text
        pages.find(n=>n.id===id).revision=base+1
        return {library,id,requestId,revision:base+1}
      }
      if(cmd==='knowledge' && args.op==='targets'){
        const id=args.args.id
        return {
          library:'test',id,text:texts[id],revision:pages.find(n=>n.id===id).revision,
          choices:id==='a'?[{kind:'section',label:'导言',start:0,end:4}]:[],
        }
      }
      if(cmd==='knowledge' && args.op==='points.list') return {library:'test',version:pointVersion,points:structuredClone(points),redirects:{},detached:[]}
      if(cmd==='knowledge' && args.op==='points.change'){
        window.pointWrites.push(args.args)
        pointVersion=args.args.base+1
        const {id,name,description,binding}=args.args
        const point={id,name,description,binding:binding && {...binding,title:'甲',state:'ok'},references:[],visits:null}
        const index=points.findIndex(p=>p.id===id)
        if(index===-1) points.push(point)
        else points[index]=point
        return {library:'test',requestId:args.args.requestId,action:'put',id:args.args.id,version:pointVersion}
      }
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  const editor=p.locator('.cm-content:visible')
  await editor.waitFor()
  const collect=()=>p.locator('.tools').getByRole('button',{name:'收为知识点'}).click()
  return {p,click,editor,collect}
}

test('desktop: collect point from editor selection, selection menu, draft guard, and empty sidebar page',async t=>{
  const {p,editor,collect}=await captureWorkspace(t)
  // Collapsed cursor right-click does NOT open custom selection menu.
  await editor.click()
  await editor.click({button:'right'})
  assert.equal(await p.locator('.selection-menu').count(),0)

  // Unsaved draft blocks collecting until saved.
  await p.keyboard.type('临时改动')
  await collect()
  await p.getByRole('status').filter({hasText:'Ctrl+S'}).waitFor()
  assert.equal(await p.locator('dialog[open]').count(),0)
  await p.keyboard.press('Control+z')
  await p.locator('footer .status').filter({hasText:'已保存到本机'}).waitFor()

  // Select text on line 3 ('第一段正文') and right-click -> selection menu -> 收为知识点.
  const lineBox=await p.locator('.cm-line').filter({hasText:'第一段正文'}).boundingBox()
  await p.mouse.move(lineBox.x+4,lineBox.y+lineBox.height/2)
  await p.mouse.down()
  await p.mouse.move(lineBox.x+80,lineBox.y+lineBox.height/2)
  await p.mouse.up()
  await p.mouse.click(lineBox.x+30,lineBox.y+lineBox.height/2,{button:'right'})
  const menu=p.locator('.selection-menu')
  await menu.waitFor()
  assert.equal(await menu.getByRole('menuitem').count(),4)
  await menu.getByRole('menuitem',{name:'收为知识点',exact:true}).click()

  const dialog=p.locator('dialog[open]')
  await dialog.waitFor()
  await dialog.getByLabel('知识点名称').fill('核心论点')
  assert.equal(await dialog.locator('input[type="checkbox"]').count(),0)
  await dialog.getByText(/第 3–3 行 · 亮点/).waitFor()
  await dialog.getByRole('button',{name:'调整原文范围'}).click()
  const evidence=p.getByRole('dialog',{name:'绑定原文'})
  const scope=evidence.getByLabel('引用范围')
  assert.equal(await scope.inputValue(),'range')
  assert.deepEqual(await scope.locator('option').allTextContents(),['页面','章节','元素','行范围'])
  await evidence.getByRole('button',{name:'取消'}).click()
  await dialog.getByRole('button',{name:'保存知识点'}).click()
  await dialog.waitFor({state:'hidden'})
  await p.getByRole('status').filter({hasText:'已保存知识点「核心论点」'}).waitFor()

  const writes=await p.evaluate(()=>window.pointWrites)
  assert.equal(writes.length,1)
  assert.equal(writes[0].name,'核心论点')
  assert.equal('lit' in writes[0],false)
  assert.equal(writes[0].binding.kind,'range')
  assert.equal(writes[0].binding.start,2)
  assert.equal(writes[0].binding.end,3)

  // Sidebar `…` -> `收为知识点` on empty page prefills a grey point with gentle notice.
  await p.locator('.node').filter({hasText:'空白页'}).hover()
  await p.getByRole('button',{name:'更多操作：空白页'}).click()
  await p.locator('.page-menu').getByRole('button',{name:'收为知识点'}).click()
  await dialog.waitFor()
  await dialog.locator('.seed-notice').filter({hasText:'尚无正文'}).waitFor()
  assert.equal(await dialog.getByLabel('学科归属').count(),0)
  await dialog.getByText(/岛外灰点/).waitFor()
  await p.keyboard.press('Escape')
  await dialog.waitFor({state:'hidden'})
})

test('desktop: collect the saved revision after Ctrl+S via selection, whole page menu and sidebar, even after closing',async t=>{
  const {p,click,editor,collect}=await captureWorkspace(t)
  await editor.press('Control+End')
  await p.keyboard.insertText('新')
  await editor.press('Control+s')
  await p.locator('.stat').filter({hasText:'修订 2'}).waitFor()
  const dialog=p.locator('dialog[open]')
  let count=0
  async function saveWhole(){
    await dialog.getByLabel('知识点名称').fill('整页'+(++count))
    await dialog.locator('.source').filter({hasText:'甲 · 整页'}).waitFor()
    await click('保存知识点')
    await dialog.waitFor({state:'hidden'})
  }
  await editor.press('Control+a')
  await collect()
  await saveWhole()

  await editor.press('Control+End')
  await editor.press('Shift+Home')
  await p.locator('.cm-line').filter({hasText:'第二段正文'}).click({button:'right',position:{x:32,y:12}})
  await p.getByRole('menuitem',{name:'将整页收为知识点'}).click()
  await saveWhole()

  for(const close of [false,true]){
    if (close) await click('关闭：甲')
    await p.locator('.node').filter({hasText:'甲'}).hover()
    await click('更多操作：甲')
    await p.locator('.page-menu').getByRole('button',{name:'收为知识点'}).click()
    await saveWhole()
  }
  assert.deepEqual(await p.evaluate(()=>window.pointWrites.map(w=>w.binding)),
    Array.from({length:4},()=>({note:'a',revision:2,anchor:null,start:0,end:4,kind:'page'})))
})

test('desktop: collect from sidebar still checks the retained draft of a closed tab',async t=>{
  const {p,click,editor}=await captureWorkspace(t)
  await editor.press('Control+End')
  await p.keyboard.insertText('未保存内容')
  await click('关闭：甲')
  await click('保留草稿')
  await p.locator('.node').filter({hasText:'甲'}).hover()
  await click('更多操作：甲')
  await p.locator('.page-menu').getByRole('button',{name:'收为知识点'}).click()
  await p.getByRole('status').filter({hasText:'「甲」有未保存草稿'}).waitFor()
  assert.equal(await p.locator('dialog[open]').count(),0)
})

test('desktop: collect rejects whitespace within a line and a denied clipboard write gives feedback',async t=>{
  const {p,editor,collect}=await captureWorkspace(t)
  await editor.press('Control+End')
  await editor.press('ArrowLeft')
  await editor.press('ArrowLeft')
  await editor.press('Shift+ArrowLeft')
  await editor.press('Shift+ArrowLeft')
  assert.equal(await p.evaluate(()=>getSelection().toString()),'  ')
  await collect()
  await p.getByRole('status').filter({hasText:'空白内容'}).waitFor()
  assert.equal(await p.locator('dialog[open]').count(),0)

  await p.evaluate(()=>{navigator.clipboard.writeText=async()=>{throw new Error('denied')}})
  await editor.press('Control+a')
  await p.locator('.cm-line').filter({hasText:'第一段正文'}).click({button:'right',position:{x:32,y:12}})
  await p.getByRole('menuitem',{name:'复制文字'}).click()
  await p.getByRole('status').filter({hasText:'Ctrl+C'}).waitFor()
})

test('desktop: collect rechecks selection, unsaved input and saved baseline after delayed targets',async t=>{
  const {p,editor,collect}=await captureWorkspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      const result=await invoke(cmd,args)
      if(cmd==='knowledge' && args.op==='targets') await new Promise(resolve=>window.release=resolve)
      return result
    }
  })
  for(const change of ['selection','draft','save']){
    await editor.press('Control+a')
    await collect()
    await p.waitForFunction(()=>!!window.release)
    await editor.press('Control+End')
    if(change!=='selection') await p.keyboard.insertText('改动')
    if(change==='save'){
      await editor.press('Control+s')
      await p.locator('.stat').filter({hasText:'修订 2'}).waitFor()
    }
    await p.evaluate(()=>{window.release(); delete window.release})
    const expected={selection:'选区已变化',draft:'Ctrl+S',save:'来源已变化'}
    await p.getByRole('status').filter({hasText:expected[change]}).waitFor()
    assert.equal(await p.locator('dialog[open]').count(),0)
    if(change==='draft'){
      await editor.press('Control+z')
      await p.locator('footer .status').filter({hasText:'已保存到本机'}).waitFor()
    }
  }
})

test('desktop: collect keeps the original request visible and links to receipt lookup without resending',async t=>{
  const {p,click,collect}=await captureWorkspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    let receipt
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='points.change'){
        receipt=await invoke(cmd,args)
        throw new Error('lost receipt')
      }
      if(cmd==='knowledge' && args.op==='points.lookup'){
        window.lookup=args.args
        return receipt
      }
      return invoke(cmd,args)
    }
  })
  await collect()
  await click('保存知识点')
  const pending=p.getByRole('alert').filter({hasText:'知识点变更待核对'})
  await pending.waitFor()
  await collect()
  assert.equal(await p.locator('dialog[open]').count(),0)
  await click('前往云图核对')
  await click('核对知识点变更')
  await p.getByRole('status').filter({hasText:'知识点已保存'}).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.pointWrites),[await p.evaluate(()=>window.lookup)])
  assert.equal(await p.evaluate(()=>localStorage.getItem('mycloud:desktop:points:test')),null)
})

test('desktop: cite at the cursor, create a grey destination and later light it without changing its ID',async t=>{
  const {p,click,editor}=await captureWorkspace(t)
  await editor.press('Control+End')
  await click('引用知识')
  const modal=p.getByRole('dialog',{name:'引用知识'})
  await modal.getByLabel('起点名称').fill('导数')
  await click('创建起点并继续')
  await modal.getByLabel('引用终点',{exact:true}).fill('极限')
  await click('创建灰点「极限」并引用')
  await modal.waitFor({state:'hidden'})
  const [from,to]=await p.evaluate(()=>window.pointWrites)
  assert.deepEqual([from.name,from.binding.kind,from.binding.start,from.binding.end],['导数','range',3,4])
  assert.equal(to.binding,null)
  assert.equal(await p.evaluate(()=>window.savedText),undefined)
  const markup='[极限](mc:'+from.id+'/'+to.id+')'
  await click('源码')
  assert.ok((await editor.innerText()).includes(markup))
  await click('即时编辑')
  await editor.press('Control+Home')
  const point=p.locator('.mc-point').filter({hasText:'极限'})
  await point.waitFor()
  assert.match(await point.getAttribute('class'),/mc-grey/)
  await editor.press('Control+s')
  await p.getByText('已保存到本机').waitFor()
  assert.ok((await p.evaluate(()=>window.savedText)).endsWith(markup))
  await point.click({modifiers:['Control']})
  await p.locator('.details').getByText('岛外 · 暂无有效原文').waitFor()
  await click('返回笔记')
  await click('收为知识点')
  await p.getByLabel('知识点名称').fill('极限')
  await click('关联已有灰点')
  await p.locator('dialog[open]').waitFor({state:'hidden'})
  await p.getByRole('status').filter({hasText:'已保存知识点「极限」'}).waitFor()
  const updated=await p.evaluate(()=>window.pointWrites.at(-1))
  assert.equal(updated.id,to.id)
  assert.equal(updated.binding.kind,'page')
  assert.equal(updated.binding.revision,2)
  assert.doesNotMatch(await point.getAttribute('class'),/mc-grey/)
})

test('desktop: the origin can be cited explicitly, and a saved self-embed stops at one level',async t=>{
  const {p,click,editor}=await captureWorkspace(t)
  const id=await p.evaluate(()=>{
    const id=crypto.randomUUID()
    const binding={note:'a',title:'甲',state:'ok',revision:1,kind:'page',anchor:null,start:0,end:4}
    window.fixturePoints.push(
      {id,name:'全篇',description:'',binding,references:[],visits:null},
      {id:crypto.randomUUID(),name:'全篇摘要',description:'',binding:null,references:[],visits:null})
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='preview'){
        const page=await invoke('read_note',{id:args.args.id})
        return {library:'test',...args.args,...binding,parts:[{text:page.text}]}
      }
      const result=await invoke(cmd,args)
      if(cmd==='save_note'){
        binding.revision=result.revision
        binding.end=args.request.text.split('\n').length
      }
      return result
    }
    return id
  })
  await editor.press('Control+End')
  await click('引用知识')
  const dialog=p.getByRole('dialog',{name:'引用知识'})
  assert.equal(await dialog.getByRole('option',{selected:true}).getAttribute('aria-label'),'引用终点：全篇摘要')
  await dialog.getByLabel('引用终点',{exact:true}).fill('全篇')
  const option=dialog.getByRole('option',{name:'引用终点：全篇（自引）',selected:true})
  assert.equal(await option.count(),1)
  assert.match(await option.innerText(),/自引/)
  await click('动态嵌入')
  await option.click()
  await editor.press('Control+s')
  await p.getByText('已保存到本机').waitFor()
  assert.ok((await p.evaluate(()=>window.savedText)).includes('[全篇](mc:'+id+'/'+id+' "mc:embed")'))
  await p.locator('.mc-embed-body').getByRole('button',{name:'全篇'}).waitFor()
  assert.equal(await p.locator('.mc-embed-node').count(),1)
})

test('desktop: crossing ranges require an explicit origin, a single embedded level stays navigable after renaming',async t=>{
  const {p,click,editor}=await captureWorkspace(t)
  const [a,b,c]=await p.evaluate(()=>{
    const [a,b,c]=[crypto.randomUUID(),crypto.randomUUID(),crypto.randomUUID()]
    for(const [id,name,note,start,end] of [[a,'定理','a',0,3],[b,'推导','a',2,4],[c,'公式','empty',0,1]]){
      window.fixturePoints.push({id,name,description:'',binding:{
        note,title:note==='a'?'甲':'空白页',anchor:id.replaceAll('-',''),kind:'range',revision:1,start,end,state:'ok'
      },references:[],visits:null})
    }
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    window.previewReads=[]
    ipc.invoke=async(cmd,args)=>{
      if (cmd==='knowledge' && args.op==='preview'){
        window.previewReads.push(args.args)
        return {library:'test',...args.args,start:0,end:1,title:'空白页',state:'ok',revision:1,
          token:'t',parts:[{text:'[旧称](mc:'+c+'/'+a+' "mc:embed")'}]}
      }
      return invoke(cmd,args)
    }
    return [a,b,c]
  })
  await p.locator('.cm-line').filter({hasText:'第一段正文'}).click({position:{x:16,y:10}})
  await p.keyboard.press('Control+Alt+k')
  const modal=p.getByRole('dialog',{name:'引用知识'})
  const query=modal.getByLabel('引用终点',{exact:true})
  assert.equal(await query.isDisabled(),true)
  await modal.getByLabel('引用起点').selectOption(b)
  await click('动态嵌入')
  await query.fill('公式')
  await query.press('Enter')
  await modal.waitFor({state:'hidden'})
  await editor.press('Control+Home')
  const nested=p.locator('.mc-embed-body button')
  await nested.waitFor()
  assert.equal(await nested.innerText(),'定理')
  assert.equal(await p.locator('.mc-embed-node').count(),1)
  const reads=await p.evaluate(()=>window.previewReads)
  assert.ok(reads.length>0 && reads.every(r=>r.id==='empty'))
  await click('源码')
  assert.ok((await editor.innerText()).includes('[公式](mc:'+b+'/'+c+' "mc:embed")'))
  await click('即时编辑')
  await p.evaluate(()=>window.fixturePoints[2].name='公式新名称')
  await click('知识云图')
  await click('返回笔记')
  await p.locator('.mc-embed-source').getByText('公式新名称').or(p.getByRole('button',{name:'打开来源：公式新名称'})).first().waitFor()
  assert.ok(a!==b)
})

test('desktop: detaching checks the live target and keeps the embed on a conflicting image definition',async t=>{
  const {p,click,editor}=await captureWorkspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if (cmd==='knowledge' && args.op==='preview'){
        return {library:'test',...args.args,start:0,end:1,title:'空白页',state:'ok',revision:1,
          token:'verified',parts:[{text:'来源正文'}]}
      }
      if (cmd==='knowledge' && args.op==='detach'){
        window.detachRequest=args.args
        throw '转写会改变图片引用，请核对两篇文章中的图片定义'
      }
      return invoke(cmd,args)
    }
  })
  const draft='实时草稿🙂\n\n[来源](empty.md "mc:embed")\n\n本页文字'
  await editor.press('Control+a')
  await p.keyboard.insertText(draft)
  await click('转为正文')
  await click('确认')
  await p.getByText(/转写会改变图片引用/).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.detachRequest),{id:'empty',anchor:null,token:'verified',line:2,draft})
  await click('源码')
  assert.ok((await editor.innerText()).includes('[来源](empty.md "mc:embed")'))
  assert.equal(await p.evaluate(()=>window.savedText),undefined)
})

test('desktop: cancelled citation leaves the draft alone; an uncertain grey point never inserts a delayed marker',async t=>{
  const {p,click,editor}=await captureWorkspace(t)
  await editor.press('Control+End')
  await p.keyboard.insertText('草稿')
  await click('引用知识')
  await p.getByText(/要先保存这篇笔记/).waitFor()
  await p.keyboard.press('Escape')
  await p.locator('dialog[open]').waitFor({state:'hidden'})
  assert.equal(await p.evaluate(()=>window.savedText),undefined)
  await editor.press('Control+z')
  await p.getByText('已保存到本机').waitFor()
  await editor.press('Control+End')
  await click('引用知识')
  await p.getByLabel('起点名称').fill('起点')
  await click('创建起点并继续')
  await p.getByLabel('引用终点',{exact:true}).waitFor()
  await p.keyboard.press('Escape')
  await p.locator('dialog[open]').waitFor({state:'hidden'})
  assert.equal(await p.evaluate(()=>window.pointWrites.length),1)

  // A range is an interval of lines, not of characters: appending text on
  // the final line is still a valid origin, even before saving.
  await editor.press('Control+End')
  await p.keyboard.insertText('追加')
  await click('引用知识')
  await p.getByLabel('引用终点',{exact:true}).fill('新问题')
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    let prior
    ipc.invoke=async(cmd,args)=>{
      if (cmd==='knowledge' && args.op==='points.change'){
        prior=await invoke(cmd,args)
        await new Promise(resolve=>window.release=resolve)
        throw new Error('receipt lost')
      }
      if (cmd==='knowledge' && args.op==='points.lookup') return prior
      return invoke(cmd,args)
    }
  })
  await click('创建灰点「新问题」并引用')
  await p.waitForFunction(()=>window.release!==undefined)
  await p.keyboard.press('Escape')
  assert.equal(await p.getByLabel('关闭知识引用').isDisabled(),true)
  await p.evaluate(()=>window.release())
  await click('前往云图核对')
  await click('核对知识点变更')
  await p.getByRole('status').filter({hasText:'知识点已保存'}).waitFor()
  await click('返回笔记')
  await click('源码')
  assert.equal(await p.evaluate(()=>window.pointWrites.length),2)
  assert.match(await editor.innerText(),/追加/)
  assert.doesNotMatch(await editor.innerText(),/mc:/)
  assert.equal(await p.evaluate(()=>window.savedText),undefined)
})

test('desktop: trace revalidates the exact citation and opens the source line, not the start of its range',async t=>{
  const {p,click}=await captureWorkspace(t)
  const [from,target]=await p.evaluate(()=>{
    const from=crypto.randomUUID(), target=crypto.randomUUID()
    const binding={note:'a',title:'甲',state:'ok',revision:1,kind:'page',anchor:null,start:0,end:4}
    window.fixturePoints.push(
      {id:from,name:'论点',description:'',binding,references:[{target,line:2,embed:true}],visits:null},
      {id:target,name:'问题',description:'',binding:null,references:[],visits:null})
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='points.read'){
        window.traceRequest=args.args
        return {library:'test',...binding}
      }
      return invoke(cmd,args)
    }
    return [from,target]
  })
  await click('知识云图')
  await click('引用清单')
  const dialog=p.getByRole('dialog',{name:'引用清单'})
  await dialog.getByText('嵌入 · 第 3 行').waitFor()
  await dialog.getByRole('button',{name:/打开出处/}).click()
  async function checkSourceLine() {
    await p.locator('.cm-content:focus').waitFor()
    // The counter can briefly be correct before the browser's selectionchange
    // following focus reaches the previously hidden editor.
    await p.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
    assert.match(await p.locator('.stat').innerText(),/第 3 行/)
  }
  await checkSourceLine()
  const request=await p.evaluate(()=>window.traceRequest)
  assert.equal(request.id,from)
  assert.deepEqual(request.citation,{target,line:2,embed:true})
  await p.keyboard.press('Alt+ArrowLeft')
  await click('查看知识点：论点')
  await p.getByRole('button',{name:'第 3 行 · 嵌入'}).click()
  await checkSourceLine()
  await p.keyboard.press('End')
  await p.keyboard.insertText('。')
  await p.keyboard.press('Control+s')
  await p.waitForFunction(()=>window.savedText!==undefined)
  assert.equal(await p.evaluate(()=>window.savedText.split('\n')[2]),'第一段正文。')
})

test('desktop: local backup selection, retention, validation and deletion stay scoped to the current library',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    const status={enabled:false,automatic:false,backupMinutes:30,keepAuto:5,keepSync:3,cleanup:false,upload:'exit',uploadMinutes:60}
    const backups=['manual','sync'].map((kind,i)=>({id:String(i),kind,time:'备份'+i,pages:2,assets:3,bytes:1024}))
    window.requested=[]
    ipc.invoke=(cmd,args)=>{
      if(cmd!=='vault') return invoke(cmd,args)
      const req=args.request
      window.requested.push(req)
      if(req.action==='settings') Object.assign(status,req)
      if(req.action==='automatic') status.automatic=req.enabled
      if(req.action==='backups') return {backups}
      if(req.action==='removeBackups') return {backups:backups.filter(b=>!req.ids.includes(b.id)),message:'删除完成'}
      return {status:{...status},message:req.action==='verify'?'核验成功':''}
    }
  })
  await click('打开知识库')
  await click('备份与同步')
  await p.getByText('备份间隔与清理策略').click()
  await p.getByRole('checkbox',{name:'自动清理'}).check()
  await p.getByLabel('自动备份保留份数').fill('0')
  await click('应用策略')
  assert.equal(await p.evaluate(()=>window.requested.length),1)
  await p.getByLabel('自动备份保留份数').fill('6')
  await click('应用策略')
  assert.deepEqual(await p.evaluate(()=>window.requested.at(-1)),{
    action:'settings',library:'test',backupMinutes:30,keepAuto:6,keepSync:3,cleanup:true,upload:'exit',uploadMinutes:60,
  })
  await p.getByRole('checkbox',{name:'自动备份'}).check()
  await p.getByText(/开库及每 30 分钟/).waitFor()
  await click('管理本机备份')
  await click('核验 备份0')
  await p.getByText('核验成功',{exact:true}).waitFor()
  await p.getByRole('checkbox',{name:'选择 备份1'}).check()
  await click('删除所选')
  await p.getByText(/永久删除 1 份 · 1.0 KiB/).waitFor()
  await click('取消')
  assert.equal(await p.evaluate(()=>window.requested.at(-1).action),'verify')
  await click('删除所选')
  await click('确认删除')
  await p.getByText('删除完成',{exact:true}).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.requested.at(-1)),{action:'removeBackups',library:'test',ids:['1']})
  assert.equal(await p.getByRole('checkbox',{name:'选择 备份1'}).count(),0)
  await click('恢复 备份0')
  assert.deepEqual(await p.evaluate(()=>window.requested.at(-1)),{action:'restore',library:'test',backupId:'0'})
})

test('desktop: open never overwrites, review compares Markdown and only the approved proposal is submitted',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    const status={enabled:true,base:'A',automatic:false,repo:'example/notes',branch:'data',upload:'exit'}
    const change={id:'page:a',title:'数学 / 极限',local:'修改正文',remote:'修改正文',removed:false,body:true,conflict:true,result:'待选择'}
    const preview={token:'first',device:'公司电脑',diverged:true,changes:[change],blocked:'请先选择'}
    window.requested=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd!=='vault') return invoke(cmd,args)
      const req=args.request
      window.requested.push(req)
      if(req.action==='check') return {status,incoming:'B',preview}
      if(req.action==='diff') return {diff:{local:'公共段落\n本机修改',remote:'公共段落\n云端修改'}}
      if(req.action==='preview') return {preview:{...preview,token:'approved',blocked:null,changes:[{...change,result:'采用云端，舍弃本机变化'}]}}
      if(req.action==='apply') return {status:{...status,base:'B'},library:await invoke('select_library',{action:'open'})}
      return {status}
    }
  })
  await click('打开知识库')
  await click('查看差异')
  const modal=p.getByRole('dialog',{name:'备份与同步'})
  await modal.getByText(/公司电脑/).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.requested.map(r=>r.action)),['status','check'])
  await click('对照正文')
  await modal.getByText(/云端修改/).waitFor()
  assert.equal(await modal.getByText(/公共段落/).count(),0)
  await click('查看完整正文')
  assert.equal(await modal.getByLabel('本机正文',{exact:true}).inputValue(),'公共段落\n本机修改')
  await modal.getByRole('button',{name:'稍后处理'}).click()
  await click('备份与同步')
  assert.equal(await modal.getByRole('button',{name:'核对结果'}).isDisabled(),true)
  await click('保留云端')
  await modal.getByText(/舍弃本机变化/).waitFor()
  await click('核对结果')
  assert.equal(await p.evaluate(()=>window.requested.at(-1).action),'preview')
  await click('确认合并')
  await modal.waitFor({state:'hidden'})
  assert.deepEqual(await p.evaluate(()=>window.requested.at(-1)),{
    action:'apply',commit:'B',token:'approved',mode:'merge',choices:{'page:a':'remote'},library:'test',
  })
})

async function incomingKnowledge(t,unreadable) {
  const {p,click}=await workspace(t)
  await p.evaluate(unreadable=>{
    if (unreadable) localStorage.setItem('mycloud:desktop:'+unreadable+':test','invalid')
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    const status={enabled:true,base:'A',automatic:false,repo:'example/notes',branch:'data',upload:'exit'}
    const change={id:'point:remote',title:'远端知识',local:'',remote:'新增知识',removed:false,body:false,conflict:false,result:'采用云端'}
    const preview={token:'first',device:'样例',diverged:false,changes:[change]}
    window.applied=false
    const added=[{id:crypto.randomUUID(),name:'远端知识',description:'',binding:null,references:[],visits:null}]
    let initialRead=true
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='points.list' && window.applied){
        const data=await invoke(cmd,args)
        if(initialRead){
          initialRead=false
          await new Promise(resolve=>{window.releasePoints=resolve})
        }
        return {...data,version:1+added.length,points:[...data.points,...added]}
      }
      if(cmd==='knowledge' && args.op==='points.change'){
        const {base,id,name,binding,action,requestId}=args.args
        if(base!==1+added.length) return {library:'test',rejected:'知识版本已过期'}
        added.push({id,name,description:'',binding:{...binding,state:'ok',title:'乙'},references:[],visits:null})
        return {library:'test',action,id,requestId,version:base+1}
      }
      if(cmd!=='vault') return invoke(cmd,args)
      if(args.request.action==='check') return {status,incoming:'B',preview}
      if(args.request.action==='apply'){
        window.applied=true
        return {status:{...status,base:'B'},library:await invoke('select_library',{action:'open'})}
      }
      return {status}
    }
  },unreadable)
  await click('打开知识库')
  await p.getByRole('button',{name:'查看差异'}).waitFor()
  return {p,click}
}

for (const scope of ['points','tree']) {
  test('desktop: closing a warning or refreshing cannot authorize receive with an unreadable '+scope+' record',async t=>{
    const {p,click}=await incomingKnowledge(t,scope)
    await click('知识云图')
    if(scope==='points') await click('关闭提示')
    await p.getByRole('button',{name:'刷新云图',disabled:false}).waitFor()
    await click('返回笔记')
    await click('查看差异')
    await click('核对结果')
    await click('确认采用云端')
    await p.getByRole('alert').filter({hasText:/核对.*操作/}).waitFor()
    assert.equal(await p.evaluate(()=>window.applied),false)
    assert.equal(await p.evaluate(key=>localStorage.getItem(key),'mycloud:desktop:'+scope+':test'),'invalid')
  })
}

test('desktop: same-library receive updates citation targets and the collection version',async t=>{
  const {p,click}=await incomingKnowledge(t)
  await click('查看差异')
  await click('核对结果')
  await click('确认采用云端')
  await p.getByLabel('查看整库同步状态').filter({hasText:'已同步'}).waitFor()
  await p.evaluate(()=>window.releasePoints())
  await click('展开：甲')
  await click('乙')
  await p.getByRole('tab',{name:'乙',selected:true}).waitFor()
  await p.locator('.cm-content:visible').press('Control+End')
  await click('引用知识')
  await p.getByLabel('引用终点',{exact:true}).fill('远端知识')
  await p.getByRole('option',{name:'引用终点：远端知识'}).waitFor()
  assert.match(await p.getByLabel('查看整库同步状态').innerText(),/已同步/)
  await p.keyboard.press('Escape')
  await p.locator('.tools').getByRole('button',{name:'收为知识点'}).click()
  await p.getByLabel('知识点名称').fill('接收后收集')
  await click('保存知识点')
  await p.locator('.page-points button').filter({hasText:'接收后收集'}).waitFor()
  await p.getByLabel('查看整库同步状态').filter({hasText:'待同步'}).waitFor()
})

test('desktop: switching can stop waiting on a network check without disabling local library selection',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    const status={enabled:true,automatic:false,base:'A',upload:'exit'}
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='vault' && args.request.action==='status') {
        if(args.request.library==='test') return {status}
        window.newSettings=true
        return {status:{enabled:false,automatic:false}}
      }
      if(cmd==='vault' && args.request.action==='check') {
        return new Promise(resolve=>{window.release=()=>resolve({status,incoming:'B'})})
      }
      if(cmd==='select_library' && args.action==='create') return {id:'other',name:'新库',pages:[],treeVersion:1}
      if(cmd==='knowledge' && args.library==='other') return {library:'other',version:1,points:[],redirects:{},detached:[]}
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await p.getByLabel('查看整库同步状态').filter({hasText:'检查云端'}).waitFor()
  await p.getByRole('button',{name:/切换知识库/}).click()
  await click('直接切换')
  await click('新建知识库')
  await p.getByRole('button',{name:'新建第一个页面'}).waitFor()
  await p.evaluate(()=>window.release())
  await p.waitForFunction(()=>window.newSettings)
  assert.equal(await p.getByText(/云端有变更/).count(),0)
})

test('desktop: a damaged same-text trace can be postponed across reopen or explicitly discarded',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(async()=>{
    const note=await window.__TAURI_INTERNALS__.invoke('read_note',{id:'a'})
    await new Promise((resolve,reject)=>{
      const open=indexedDB.open('mycloud-desktop',1)
      open.onupgradeneeded=()=>open.result.createObjectStore('drafts')
      open.onsuccess=()=>{
        const tx=open.result.transaction('drafts','readwrite')
        tx.objectStore('drafts').put({...note,changes:['损坏']},['test',note.id])
        tx.oncomplete=()=>{open.result.close();resolve()}
        tx.onabort=()=>reject(tx.error)
      }
      open.onerror=()=>reject(open.error)
    })
  })
  await click('打开知识库')
  await p.getByText('正文相同，编辑轨迹无法恢复').waitFor()
  assert.equal(await p.getByRole('button',{name:'恢复草稿'}).count(),0)
  await click('稍后核对')
  await p.getByText('从侧栏打开已有笔记').waitFor()
  await p.reload()
  await click('打开知识库')
  await click('保留正文，丢弃轨迹')
  await p.getByText('已保存到本机').waitFor()
  await p.reload()
  await click('打开知识库')
  await p.getByText('已保存到本机').waitFor()
  assert.equal(await p.locator('.restore').count(),0)
  assert.match(await p.locator('.cm-content:visible').innerText(),/原文/)
})

for (const enabled of [false,true]) {
  test('desktop: one close request during automatic backup finishes safely, sync='+enabled,async t=>{
    const {p,click}=await workspace(t)
    await p.evaluate(enabled=>{
      const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
      const status={enabled,automatic:true,upload:'exit',base:'A',backupMinutes:30}
      window.calls=[]
      ipc.invoke=async(cmd,args)=>{
        if(cmd==='plugin:window|destroy') return window.calls.push('destroy')
        if(cmd!=='vault') return invoke(cmd,args)
        window.calls.push(args.request.action)
        if(args.request.action==='autoBackup') return new Promise(resolve=>{
          window.finishBackup=()=>resolve({status,backedUp:true})
        })
        return {status}
      }
    },enabled)
    await click('打开知识库')
    await p.waitForFunction(()=>!!window.finishBackup)
    await p.evaluate(()=>{void window.requestClose()})
    await p.getByText('正在完成本机自动备份…').waitFor()
    assert.deepEqual(await p.evaluate(()=>window.calls),['status','autoBackup'])
    await p.evaluate(()=>window.finishBackup())
    await p.waitForFunction(()=>window.calls.includes('destroy'))
    assert.deepEqual(await p.evaluate(()=>window.calls),enabled
      ? ['status','autoBackup','sync','destroy'] : ['status','autoBackup','destroy'])
  })
}

test('desktop: the close prompt defers periodic backup and saves before the exit upload',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke, interval=window.setInterval
    window.setInterval=(fn,ms,...args)=>{
      if(ms!==60000) return interval(fn,ms,...args)
      window.tick=fn
      return 0
    }
    window.calls=[]
    ipc.invoke=async(cmd,args)=>{
      if (cmd==='vault') {
        window.calls.push(args.request.action)
        return {status:{enabled:true,automatic:true,backupMinutes:1,upload:'exit',base:'A'}}
      }
      if (cmd==='save_note') {
        const {library,id,requestId,base}=args.request
        window.calls.push('save')
        return {library,id,requestId,revision:base+1}
      }
      if (cmd==='plugin:window|destroy') return window.calls.push('destroy')
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await p.getByLabel('查看整库同步状态').filter({hasText:'已同步'}).waitFor()
  await p.locator('.cm-content:visible').press('A')
  await p.evaluate(()=>window.requestClose())
  await p.getByRole('button',{name:'保存并退出'}).waitFor()
  await p.evaluate(()=>window.tick())
  await click('保存并退出')
  await p.waitForFunction(()=>window.calls.includes('destroy'))
  assert.deepEqual(await p.evaluate(()=>window.calls),['status','autoBackup','check','save','sync','destroy'])
})

test('desktop: repairing a shared embed immediately updates the knowledge sidebar',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    const anchor='a'.repeat(32)
    const text='# 甲\n\n内容\n\n# 乙\n\n[共用](a.md#mc-'+anchor+' "mc:embed")'
    let state='missing'
    ipc.invoke=async(cmd,args)=>{
      const binding={note:'a',title:'甲',anchor,revision:1,kind:'range',start:0,end:3,state}
      if(cmd==='read_note') return {id:'a',revision:1,assets:[],text}
      if(cmd==='knowledge'){
        const lib={library:'test'}
        if(args.op==='targets') return {...lib,id:'a',revision:1,text,choices:[{kind:'section',start:0,end:3,label:'甲'}]}
        if(args.op==='points.list') return {...lib,version:1,redirects:{},detached:[],
          points:[{id:'p',name:'共用位置',description:'',binding,references:[]}]}
        if(args.op==='preview') return {...lib,...binding,id:'a',parts:[]}
        if(args.op==='anchors' && args.args.repair && args.args.anchor===anchor && args.args.kind==='section') {
          state='ok'
          return {...lib,...binding,id:'a',state}
        }
      }
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  const point=p.locator('.page-points button',{hasText:'共用位置'})
  await point.filter({hasText:'待定位'}).waitFor()
  await click('重新定位')
  await p.getByLabel('引用范围').selectOption('section')
  await click('确认重新定位')
  await point.filter({hasText:'1–3'}).waitFor()
  assert.ok(await point.isEnabled())
  await p.locator('.mc-embed-node[data-state=ok]').waitFor()
})

test('desktop: removing evidence lists and confirms the exact outgoing occurrences',async t=>{
  const {p,click}=await workspace(t)
  await p.setViewportSize({width:1360,height:850})
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='knowledge' && args.op==='points.list'){
        const data=await invoke(cmd,args)
        const [from]=data.points
        const target={...from,id:'grey',name:'疑问',binding:null}
        const references=window.change ? [] : [0,2,2].map(line=>({target:'grey',line,embed:false}))
        return {...data,version:window.change?2:1,points:[{...from,references,binding:window.change?null:from.binding},target]}
      }
      if(cmd==='knowledge' && args.op==='points.change'){
        window.change=args.args
        return {...args.args,version:2}
      }
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await click('知识云图')
  await click('查看知识点：精度')
  await click('编辑知识点')
  await click('移除原文绑定')
  const dialog=p.getByRole('dialog',{name:'编辑知识点'})
  await dialog.getByText(/第 1、3 行的\s*3 处引用将停止连线/).waitFor()
  assert.equal(await p.evaluate(()=>window.change),undefined)
  await click('确认调整原文')
  await dialog.waitFor({state:'hidden'})
  const request=await p.evaluate(()=>window.change)
  assert.equal(request.binding,null)
  assert.deepEqual(request.detaching,{note:'b',revision:1,lines:[0,2,2]})
})

test('desktop: a dismissed command error does not hide a persistent backup failure',async t=>{
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__,invoke=ipc.invoke
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='vault' && args.request.action==='backup') throw '磁盘空间不足'
      if(cmd==='vault' && args.request.action==='verify') throw '不是有效快照'
      return invoke(cmd,args)
    }
  })
  await click('打开知识库')
  await click('备份与同步')
  await click('立即备份')
  await p.getByText('本机备份失败：磁盘空间不足').waitFor()
  await click('核验备份')
  await p.getByText('不是有效快照').waitFor()
  await click('关闭备份与同步')
  await click('备份与同步')
  await p.getByText('本机备份失败：磁盘空间不足').waitFor()
  assert.equal(await p.getByText('不是有效快照').count(),0)
})
