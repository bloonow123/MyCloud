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

async function dragWorkspace(t,pages) {
  const {p,click}=await workspace(t,{sample:true})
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
  await click('新建知识库')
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

test('desktop: a dirty buffer not yet in IndexedDB blocks clearing pictures from another page',async t=>{
  const {p,click}=await workspace(t)
  await click('新建知识库')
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
          blockingPoints:[{point:true,home:true,id:'n',title:'精度',anchor:null}],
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
  await click('新建知识库')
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

async function islandWorkspace(t) {
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    let treeVersion=1, pointVersion=1
    const pages=[
      {id:'root',title:'物理',parent:null,position:1,revision:1,island:false},
      {id:'child',title:'光学',parent:'root',position:1,revision:1,island:false},
      {id:'leaf',title:'透镜',parent:'child',position:1,revision:1,island:false},
    ]
    const points=[]
    window.islandChanges=[]
    window.pointWrites=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='select_library') return {id:'test',name:'样例库',pages:structuredClone(pages),treeVersion}
      if(cmd==='read_tree') return {library:'test',notes:structuredClone(pages),treeVersion}
      if(cmd==='change_tree' && args.request.action==='island'){
        window.islandChanges.push(args.request)
        const target=pages.find(n=>n.id===args.request.id)
        target.island=args.request.pinned
        if(args.request.pinned && target.parent){
          pages.find(n=>n.id===target.parent).island=true
        } else if(!args.request.pinned && !target.parent){
          for(const page of pages) if(page.parent===target.id) page.island=false
        }
        treeVersion=args.request.base+1
        return {library:'test',requestId:args.request.requestId,action:'island',id:target.id,treeVersion}
      }
      if(cmd==='knowledge' && args.op==='points.list') return {library:'test',version:pointVersion,points:structuredClone(points)}
      if(cmd==='knowledge' && args.op==='points.change'){
        window.pointWrites.push(args.args)
        pointVersion=args.args.base+1
        points.push({
          id:args.args.id,name:args.args.name,question:args.args.question,lit:args.args.lit,
          home:args.args.home,aliases:args.args.aliases,bindings:[],references:[],visits:null,
        })
        return {library:'test',requestId:args.args.requestId,action:'put',id:args.args.id,version:pointVersion}
      }
      return invoke(cmd,args)
    }
  })
  await click('新建知识库')
  await click('展开：物理')
  await click('展开：光学')
  const menu=async title=>{
    await p.locator('.node').filter({hasText:title}).hover()
    await click('更多操作：'+title)
    return p.locator('.page-menu')
  }
  return {p,click,menu}
}

test('desktop: sidebar pins level-1/2 islands, hides depth-3 toggle, and empty islands create points',async t=>{
  const {p,click,menu}=await islandWorkspace(t)

  // Depth-3 page has no island action in the sidebar menu.
  const leaf=await menu('透镜')
  await leaf.getByRole('button',{name:'收为知识点'}).waitFor()
  assert.equal(await leaf.getByRole('button',{name:/母岛|子岛/}).count(),0)
  await p.keyboard.press('Escape')

  // Pin depth-2 page -> auto-pins depth-1 mother island.
  await menu('光学')
  await click('固定为云图子岛')
  await p.getByRole('status').filter({hasText:'已固定为云图子岛「光学」'}).waitFor()

  // Verify depth-1 menu now reflects pinned status.
  const root=await menu('物理')
  await root.getByRole('button',{name:'取消固定母岛'}).waitFor()
  await root.getByText(/同时取消直属子岛的固定。.*不会删除知识点或正文。/).waitFor()
  await p.keyboard.press('Escape')

  // Open 知识云图: 0 points, but pinned islands suppress .empty-map and render clickable islands.
  await click('知识云图')
  const canvas=p.locator('.map canvas')
  await canvas.waitFor()
  assert.equal(await p.locator('.empty-map').count(),0)
  const box=await canvas.boundingBox()
  await p.mouse.click(box.x+box.width/2,box.y+(box.height-44)/2)
  await p.locator('.details').waitFor()
  await p.locator('.details').getByText(/空岛/).waitFor()
  await p.locator('.details').getByRole('button',{name:'在此岛新建知识点'}).click()
  const dialog=p.locator('dialog[open]')
  await dialog.waitFor()
  const homeValue=await dialog.getByLabel('学科归属').inputValue()
  assert.ok(homeValue==='child' || homeValue==='root')
  await dialog.getByLabel('知识点名称').fill('折射定律')
  await dialog.getByRole('button',{name:'保存知识点'}).click()
  await dialog.waitFor({state:'hidden'})
  const writes=await p.evaluate(()=>window.pointWrites)
  assert.equal(writes.length,1)
  assert.equal(writes[0].name,'折射定律')
  assert.equal(writes[0].home,homeValue)
})

test('desktop: sidebar unpin clears the selected empty island even when the map is hidden',async t=>{
  const {p,click,menu}=await islandWorkspace(t)
  await menu('物理')
  await click('固定为云图母岛')
  await p.getByRole('status').filter({hasText:'已固定为云图母岛「物理」'}).waitFor()
  await click('知识云图')
  const canvas=p.locator('.map canvas[data-level="region"]')
  const box=await canvas.boundingBox()
  await canvas.click({position:{x:box.width/2,y:box.height/2}})
  await p.locator('.details').getByText('领域母岛 · 空岛').waitFor()
  await click('返回笔记')
  await menu('物理')
  await click('取消固定母岛')
  await p.getByRole('status').filter({hasText:'已取消固定母岛「物理」'}).waitFor()
  await click('知识云图')
  await p.locator('.empty-map').getByText('从一个问题开始').waitFor()
  assert.equal(await p.locator('.details').count(),0)
  assert.equal(await p.getByRole('button',{name:'在此岛新建知识点'}).count(),0)
})

async function captureWorkspace(t) {
  const {p,click}=await workspace(t)
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    let pointVersion=1
    const pages=[
      {id:'a',title:'甲',parent:null,position:1,revision:1,island:false},
      {id:'empty',title:'空白页',parent:null,position:2,revision:1,island:false},
    ]
    const texts={
      a:'# 导言\n\n第一段正文\n第二段正文  补充',
      empty:'',
    }
    const points=[]
    window.pointWrites=[]
    ipc.invoke=async(cmd,args)=>{
      if(cmd==='select_library') return {id:'test',name:'样例库',pages:structuredClone(pages),treeVersion:1}
      if(cmd==='read_tree') return {library:'test',notes:structuredClone(pages),treeVersion:1}
      if(cmd==='read_note') return {id:args.id,text:texts[args.id],assets:[],revision:pages.find(n=>n.id===args.id).revision}
      if(cmd==='save_note'){
        const {library,id,requestId,base,text}=args.request
        texts[id]=text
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
      if(cmd==='knowledge' && args.op==='points.list') return {library:'test',version:pointVersion,points:structuredClone(points)}
      if(cmd==='knowledge' && args.op==='points.change'){
        window.pointWrites.push(args.args)
        pointVersion=args.args.base+1
        points.push({
          id:args.args.id,name:args.args.name,question:args.args.question,lit:args.args.lit,
          home:args.args.home,aliases:args.args.aliases,
          bindings:args.args.bindings.map(b=>({...b,title:'甲',kind:b.kind??'page',start:b.start??0,end:b.end??4,state:'ok'})),
          references:[],visits:null,
        })
        return {library:'test',requestId:args.args.requestId,action:'put',id:args.args.id,version:pointVersion}
      }
      return invoke(cmd,args)
    }
  })
  await click('新建知识库')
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
  const litCheckbox=dialog.locator('input[type="checkbox"]')
  assert.equal(await litCheckbox.isDisabled(),false)
  await litCheckbox.check()
  await dialog.getByRole('button',{name:'保存知识点'}).click()
  await dialog.waitFor({state:'hidden'})
  await p.getByRole('status').filter({hasText:'已创建知识点「核心论点」'}).waitFor()

  const writes=await p.evaluate(()=>window.pointWrites)
  assert.equal(writes.length,1)
  assert.equal(writes[0].name,'核心论点')
  assert.equal(writes[0].lit,true)
  assert.equal(writes[0].bindings.length,1)
  assert.equal(writes[0].bindings[0].kind,'range')
  assert.equal(writes[0].bindings[0].start,2)
  assert.equal(writes[0].bindings[0].end,3)

  // Sidebar `…` -> `收为知识点` on empty page prefills a grey point with gentle notice.
  await p.locator('.node').filter({hasText:'空白页'}).hover()
  await p.getByRole('button',{name:'更多操作：空白页'}).click()
  await p.locator('.page-menu').getByRole('button',{name:'收为知识点'}).click()
  await dialog.waitFor()
  await dialog.locator('.seed-notice').filter({hasText:'尚无正文'}).waitFor()
  assert.equal(await dialog.getByLabel('学科归属').inputValue(),'empty')
  assert.equal(await dialog.locator('input[type="checkbox"]').isDisabled(),true)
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
  async function saveWhole(){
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
  assert.deepEqual(await p.evaluate(()=>window.pointWrites.map(w=>w.bindings)),
    Array.from({length:4},()=>[{note:'a',revision:2,anchor:null}]))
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
