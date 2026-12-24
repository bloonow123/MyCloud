import test from 'node:test'
import assert from 'node:assert/strict'
import { ChangeSet, Text } from '@codemirror/state'
import { mockIPC, clearMocks } from '@tauri-apps/api/mocks'
import { openDocument } from '../src/desktop/document.ts'

const asText=text=>Text.of(text.split('\n'))
const edit=(page,text,asset)=>page.edit(asText(text),undefined,asset)
const receipt=({library,id,requestId,base})=>({library,id,requestId,revision:base+1})

// Exercise the same Vue session as WebView2. The backend and the durable
// draft slot are controlled independently to interrupt different save steps.
function setup(t,handle,beforeWrite) {
  const previous=Object.getOwnPropertyDescriptor(globalThis,'localStorage')
  const acknowledgements=new Map()
  Object.defineProperty(globalThis,'localStorage',{configurable:true,value:{
    getItem:key=>acknowledgements.get(key)??null,
    setItem:(key,value)=>acknowledgements.set(key,value),
  }})
  t.after(()=>{
    if (previous) Object.defineProperty(globalThis,'localStorage',previous)
    else delete globalThis.localStorage
  })
  globalThis.window={setTimeout,clearTimeout}
  t.after(()=>{clearMocks();delete globalThis.window})
  const slots=new Map()
  const writes=[]
  const note={id:'scratch',text:'原文',revision:1,assets:[]}
  async function drafts(library,id,value) {
    const key=library+'/'+id
    if (value===undefined) return structuredClone(slots.get(key))
    if (beforeWrite) await beforeWrite(value)
    if (value===null) slots.delete(key)
    else slots.set(key,structuredClone(value))
  }
  mockIPC(async(cmd,args)=>{
    if (cmd==='read_note') return structuredClone({...note,id:args.id})
    if (cmd==='save_note') writes.push(structuredClone(args.request))
    return handle(cmd,args.request)
  })
  return {note,writes,open:(library='home',id=note.id)=>openDocument(library,id,{drafts}),
    draft:()=>slots.get('home/scratch')}
}

test('desktop: save serializes each immutable editor buffer only once',async t=>{
  const lib=setup(t,(_cmd,request)=>receipt(request))
  const page=await lib.open()
  let conversions=0
  for (const text of ['第一稿','更新后的正文']) {
    const doc=Text.of([text])
    page.edit({toString(){conversions++;return doc.toString()}})
    await page.flush()
    await page.save()
    assert.equal(lib.writes.at(-1).text,text)
  }
  assert.equal(conversions,2)
})

test('desktop: release a receipt only for a verified durable update of that page',async t=>{
  let blocked=true
  const lib=setup(t,(_cmd,request)=>receipt(request),async value=>{
    if (value===null && blocked) throw new Error('待核草稿无法清理')
  })
  const page=await lib.open()
  edit(page,'第一次')
  await page.save()
  assert.match(page.error,/草稿/)
  blocked=false
  edit(page,'第二次')
  await page.save()
  assert.equal(lib.writes[1].release,undefined)
  edit(page,'第三次')
  await page.save()
  assert.equal(lib.writes[2].release,lib.writes[1].requestId)
  const other=await lib.open('home','other')
  edit(other,'其他页')
  await other.save()
  assert.equal(lib.writes[3].release,undefined)
})

test('desktop: pending request is durable before submission, later edits survive confirmation',async t=>{
  const started=Promise.withResolvers()
  const finish=Promise.withResolvers()
  const lib=setup(t,async (_cmd,request)=>{
    started.resolve(structuredClone(lib.draft()))
    await finish.promise
    return receipt(request)
  })
  const page=await lib.open()
  edit(page,'修改')
  const saving=page.save()
  const snapshot=await started.promise
  assert.deepEqual(snapshot.pending.request,lib.writes[0])
  await assert.rejects(page.discard(),/不能丢弃/)
  edit(page,'追加输入')
  await page.save()
  finish.resolve()
  await saving
  assert.equal(lib.writes.length,1)
  assert.equal(page.text,'追加输入')
  assert.equal(page.revision,2)
  assert.equal(page.pending,false)
  assert.equal(page.dirty,true)
  assert.equal(lib.draft().text,'追加输入')
  assert.equal(lib.draft().revision,2)
})

test('desktop: lost confirmation across restart isolates libraries and retains only newer input',async t=>{
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save') return receipt(request)
    Object.assign(lib.note,{text:request.text,revision:request.base+1})
    throw {kind:'unknown',message:'丢失响应'}
  })
  const page=await lib.open()
  edit(page,'已提交')
  await page.save()
  assert.equal(page.pending,true)
  await assert.rejects(page.discard(),/不能丢弃/)
  edit(page,'未提交的后续内容')
  await page.flush()
  const other=await lib.open('elsewhere')
  assert.equal(other.pending,false)
  assert.equal(other.recovery,undefined)
  const reopened=await lib.open()
  assert.equal(reopened.text,'已提交')
  assert.equal(reopened.pending,false)
  assert.equal(reopened.recovery.text,'未提交的后续内容')
  assert.equal(reopened.recovery.revision,2)
  assert.equal(lib.draft().pending,undefined)
  assert.equal(lib.writes.length,1)
})

test('desktop: delayed lookup keeps UTF-16 edits relative to the confirmed revision after restart',async t=>{
  let lookup=0
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save' && !lookup++) throw new Error('暂时无法核对')
    if (cmd==='save_note' && request.base===1) {
      Object.assign(lib.note,{text:request.text,revision:2})
      throw {kind:'unknown',message:'回执中断'}
    }
    return receipt(request)
  })
  const page=await lib.open()
  const base='原文📝'
  page.edit(Text.of([base]),ChangeSet.of({from:2,insert:'📝'},2))
  await page.save()
  const more=ChangeSet.of({from:4,insert:'\n补充'},4)
  const result=more.apply(Text.of([base]))
  page.edit(result,more)
  await page.flush()
  const reopened=await lib.open()
  assert.equal(reopened.pending,true)
  assert.equal(reopened.revision,2)
  await reopened.restore(asText)
  await reopened.save()
  assert.equal(reopened.pending,false)
  assert.equal(reopened.dirty,true)
  await reopened.save()
  assert.equal(lib.writes.length,2)
  assert.deepEqual(lib.writes[1].edits,[{from:4,to:4,insert:'\n补充'}])
})

test('desktop: rejected impact requires an explicit token for this exact draft',async t=>{
  const lib=setup(t,(_cmd,request)=>{
    if (!request.confirmation) throw {kind:'rejected',message:'存在反链',impact:{token:'A',items:[]}}
    return receipt(request)
  })
  const page=await lib.open()
  edit(page,'第一稿')
  await page.save()
  assert.equal(page.impact.token,'A')
  edit(page,'第二稿')
  await page.save('A')
  assert.equal(lib.writes.length,1)
  await page.save()
  await page.save(page.impact.token)
  assert.equal(lib.writes.at(-1).text,'第二稿')
  assert.equal(lib.writes.at(-1).confirmation,'A')
  assert.equal(page.dirty,false)
})

test('desktop: no receipt does not retry automatically or include later edits',async t=>{
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save') return null
    if (lib.writes.length===1) throw new Error('请求未送达')
    return receipt(request)
  })
  const page=await lib.open()
  const image={name:'image.png',data:'AA=='}
  edit(page,'![示例](assets/image.png)',image)
  await page.save()
  edit(page,'原文')
  await page.save()
  assert.equal(page.retry,true)
  assert.equal(page.pending,true)
  assert.equal(lib.writes.length,1)
  assert.deepEqual(lib.draft().pending.request.assets,[image])
  await page.save()
  assert.equal(lib.writes.length,2)
  assert.deepEqual(lib.writes[1],lib.writes[0])
  assert.equal(page.pending,false)
  assert.equal(page.dirty,true)
  assert.equal(lib.draft().text,'原文')
})

test('desktop: a definite rejection keeps the draft without a pending request',async t=>{
  const lib=setup(t,()=>{throw {kind:'rejected',message:'旧修订'}})
  const page=await lib.open()
  edit(page,'不能覆盖')
  await page.save()
  assert.equal(page.pending,false)
  assert.equal(page.dirty,true)
  assert.equal(page.error,'旧修订')
  lib.note.revision++
  const reopened=await lib.open()
  assert.equal(reopened.text,'原文')
  assert.equal(reopened.recovery.text,'不能覆盖')
  assert.equal(reopened.recovery.revision,1)
  assert.equal(reopened.revision,2)
  assert.equal(lib.writes.length,1)
})

function notAccepted({library,id,requestId,base}) {
  return {library,id,requestId,base,notAccepted:'图片类型或内容摘要不符'}
}

test('desktop: a verified preflight rejection after restart retains the full edited draft',async t=>{
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save') return notAccepted(request)
    if (lib.writes.length===1) throw new Error('未收到回复')
    return receipt(request)
  })
  const page=await lib.open()
  const image={name:'bad.png',data:'AA=='}
  const marker='![图](assets/bad.png)'
  const paste=ChangeSet.of({from:2,insert:marker},2)
  const pasted=paste.apply(Text.of(['原文']))
  page.edit(pasted,paste,image)
  await page.save()
  const more=ChangeSet.of({from:2,insert:'续写'},pasted.length)
  const draft=more.apply(pasted)
  page.edit(draft,more)
  await page.flush()
  const reopened=await lib.open()
  assert.equal(reopened.pending,false)
  assert.equal(reopened.retry,false)
  assert.match(reopened.error,/未受理/)
  assert.equal(reopened.recovery.text,draft.toString())
  assert.deepEqual(reopened.recovery.assets,[image])
  assert.deepEqual(lib.draft().changes,paste.compose(more).toJSON())
  assert.equal(lib.draft().pending,undefined)
  assert.equal(lib.draft().tail,undefined)
  await reopened.restore(asText)
  assert.deepEqual(lib.draft().assets,[image])
  const remove=ChangeSet.of({from:4,to:draft.length},draft.length)
  reopened.edit(remove.apply(draft),remove)
  await reopened.save()
  assert.equal(lib.writes.length,2)
  assert.notEqual(lib.writes[1].requestId,lib.writes[0].requestId)
  assert.equal(lib.writes[1].base,1)
  assert.deepEqual(lib.writes[1].assets,[])
  assert.equal(lib.writes[1].text,'原文续写')
  assert.deepEqual(lib.writes[1].edits,[{from:2,to:2,insert:'续写'}])
  assert.equal(reopened.dirty,false)
})

test('desktop: only a matching unaccepted result releases a live request, never resending it',async t=>{
  let mismatch=true
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save') return mismatch ? {...notAccepted(request),base:2} : notAccepted(request)
    throw new Error('未收到回复')
  })
  const page=await lib.open()
  edit(page,'![图](assets/bad.png)',{name:'bad.png',data:'AA=='})
  await page.save()
  edit(page,'修正后的正文')
  await page.save()
  assert.equal(page.pending,true)
  assert.equal(page.retry,false)
  await assert.rejects(page.discard(),/不能丢弃/)
  mismatch=false
  await page.save()
  assert.equal(page.pending,false)
  assert.equal(page.dirty,true)
  assert.match(page.error,/未受理/)
  assert.equal(lib.writes.length,1)
  assert.equal(lib.draft().text,'修正后的正文')
  assert.equal(lib.draft().pending,undefined)
  await page.discard()
  assert.equal(lib.draft(),undefined)
})

test('desktop: neither a failed lookup nor a damaged local request allows a fresh write',async t=>{
  const lib=setup(t,cmd=>{
    if (cmd==='lookup_save') throw {kind:'rejected',message:'凭据不匹配'}
    throw new Error('保存中断')
  })
  const page=await lib.open()
  edit(page,'请求正文')
  await page.save()
  await page.save()
  assert.equal(page.pending,true)
  assert.equal(page.retry,false)
  lib.draft().pending.request.text='损坏'
  const reopened=await lib.open()
  assert.equal(reopened.pending,true)
  assert.match(reopened.error,/已损坏/)
  assert.equal(reopened.recovery.text,'请求正文')
  await assert.rejects(reopened.discard(),/不能丢弃/)
  assert.equal(lib.draft().pending.request.text,'损坏')
  assert.equal(lib.writes.length,1)
})

test('desktop: closing with a draft waits for older writes and keeps only this page’s latest images',async t=>{
  const started=Promise.withResolvers()
  const finish=Promise.withResolvers()
  const lib=setup(t,assert.fail,async draft=>{
    if (draft?.text==='较旧草稿') {
      started.resolve()
      await finish.promise
    }
  })
  const page=await lib.open()
  edit(page,'较旧草稿')
  const older=page.flush()
  await started.promise
  const image={name:'image.png',data:'AA=='}
  edit(page,'![图片](assets/image.png)',image)
  const closing=page.flush()
  const other=await lib.open('home','second')
  edit(other,'另一页的输入')
  await other.flush()
  assert.equal(page.draftSaved,false)
  finish.resolve()
  await Promise.all([older,closing])
  assert.equal(page.draftSaved,true)
  const reopened=await lib.open()
  assert.equal(reopened.text,'原文')
  assert.deepEqual(reopened.recovery.assets,[image])
  await reopened.discard()
  assert.equal(reopened.recovery,undefined)
  assert.equal((await lib.open()).recovery,undefined)
  assert.equal((await lib.open('home','second')).recovery.text,'另一页的输入')
  assert.equal(lib.writes.length,0)
})

test('desktop: discard drains an in-flight write without resurrecting the discarded draft',async t=>{
  const started=Promise.withResolvers()
  const finish=Promise.withResolvers()
  const lib=setup(t,assert.fail,async draft=>{
    if (draft) {
      started.resolve()
      await finish.promise
    }
  })
  const page=await lib.open()
  edit(page,'![图片](assets/image.png)',{name:'image.png',data:'AA=='})
  const older=page.flush()
  await started.promise
  const closing=page.discard()
  finish.resolve()
  await Promise.all([older,closing])
  assert.equal(page.text,'原文')
  assert.deepEqual(page.assets,[])
  assert.equal(page.dirty,false)
  assert.equal((await lib.open()).recovery,undefined)
  assert.equal(lib.writes.length,0)
})

test('desktop: identical saved text removes a stale closed-tab slot without publishing a revision',async t=>{
  const lib=setup(t,assert.fail)
  const old=await lib.open()
  edit(old,'同一份文字')
  await old.flush()
  Object.assign(lib.note,{text:'同一份文字',revision:2})
  const reopened=await lib.open()
  assert.equal(reopened.recovery,undefined)
  assert.equal(lib.draft(),undefined)
  assert.equal(lib.writes.length,0)
})

test('desktop: cleanup failure keeps an identical draft visible until the slot can be removed',async t=>{
  let failed=true
  const lib=setup(t,assert.fail,value=>{if (!value && failed) throw Error('无法清理')})
  const old=await lib.open()
  edit(old,'重复内容')
  await old.flush()
  lib.note.text='重复内容'
  const reopened=await lib.open()
  assert.match(reopened.error,/清除/)
  assert.equal(reopened.recovery.text,'重复内容')
  assert.ok(lib.draft())
  failed=false
  await reopened.discard()
  assert.equal(lib.draft(),undefined)
})

test('desktop: a confirmed save stays visible when its old pending slot cannot be removed',async t=>{
  let removals=0
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save') return receipt(request)
    Object.assign(lib.note,{text:request.text,revision:request.base+1})
    throw {kind:'unknown',message:'回执中断'}
  },value=>{if (value===null && ++removals===1) throw Error('无法清理')})
  const old=await lib.open()
  edit(old,'已提交')
  await old.save()
  const reopened=await lib.open()
  assert.equal(reopened.pending,false)
  assert.equal(reopened.recovery.text,'已提交')
  assert.match(reopened.error,/清除/)
  assert.equal(await reopened.flush(),false)
  assert.deepEqual(lib.draft().pending.request,lib.writes[0])
  await reopened.discard()
  assert.equal(lib.draft(),undefined)
  assert.equal(lib.writes.length,1)
})

test('desktop: matching bytes cannot resolve an unconfirmed save or erase an intentional move',async t=>{
  const lib=setup(t,()=>{throw {kind:'unknown',message:'尚未核实'}})
  const old=await lib.open()
  edit(old,'回执丢失')
  await old.save()
  Object.assign(lib.note,{text:'回执丢失',revision:2})
  const reopened=await lib.open()
  assert.ok(reopened.recovery.pending)
  assert.equal(reopened.pending,true)
  assert.ok(lib.draft().pending)

  lib.note.text='甲\n甲'
  const another=await lib.open('home','another')
  const move=ChangeSet.of([{from:0,to:2},{from:3,insert:'\n甲'}],3)
  another.edit(move.apply(Text.of(['甲','甲'])),move)
  await another.flush()
  const restored=await lib.open('home','another')
  assert.equal(restored.recovery.text,lib.note.text)
  assert.deepEqual(restored.recovery.changes,move.toJSON())
  assert.equal(restored.reviewTrace,false)
  await restored.restore(asText)
  assert.equal(restored.dirty,true)
  assert.deepEqual((await lib.open('home','another')).recovery.changes,move.toJSON())
})

test('desktop: confirming a lost receipt preserves an unreadable same-text edit trace for review',async t=>{
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save') return receipt(request)
    Object.assign(lib.note,{text:request.text,revision:2})
    throw {kind:'unknown',message:'回执中断'}
  })
  const page=await lib.open()
  edit(page,'甲\n甲')
  await page.save()
  const move=ChangeSet.of([{from:0,to:2},{from:3,insert:'\n甲'}],3)
  page.edit(move.apply(Text.of(['甲','甲'])),move)
  await page.flush()
  assert.deepEqual(lib.draft().tail,move.toJSON())
  lib.draft().tail=['损坏']
  const reopened=await lib.open()
  assert.equal(reopened.pending,false)
  assert.equal(reopened.recovery.text,lib.note.text)
  assert.equal(reopened.recovery.revision,2)
  assert.match(reopened.error,/轨迹/)
  assert.equal(reopened.reviewTrace,true)
  await reopened.restore(assert.fail)
  await reopened.flush()
  await reopened.save()
  assert.deepEqual(lib.draft().changes,['损坏'])
  assert.equal(lib.writes.length,1)
  await reopened.discard()
  assert.equal(reopened.reviewTrace,false)
  assert.equal(lib.draft(),undefined)
})

test('desktop: a decodable trace cannot discard a draft if replay would produce different bytes',async t=>{
  const lib=setup(t,assert.fail)
  const page=await lib.open()
  edit(page,'暂存')
  await page.flush()
  lib.draft().text=lib.note.text
  lib.draft().changes=[[2,'别处']]
  const reopened=await lib.open()
  assert.equal(reopened.reviewTrace,true)
  assert.deepEqual(lib.draft().changes,[[2,'别处']])
  lib.draft().changes=[[2,lib.note.text]]
  assert.equal((await lib.open()).recovery,undefined)
  assert.equal(lib.draft(),undefined)
})

test('desktop: recovery keeps changed text without publishing a decodable but unrelated trace',async t=>{
  const lib=setup(t,(_cmd,request)=>receipt(request))
  const page=await lib.open()
  edit(page,'新稿')
  await page.flush()
  lib.draft().changes=[[2,'别处']]
  const reopened=await lib.open()
  assert.match(reopened.error,/轨迹/)
  await reopened.restore(asText)
  assert.equal(reopened.dirty,true)
  assert.equal(lib.draft().text,'新稿')
  await reopened.save()
  assert.equal(lib.writes[0].text,'新稿')
  assert.equal(lib.writes[0].edits,undefined)
  assert.equal(reopened.dirty,false)
})

test('desktop: delayed confirmation keeps a damaged tail but never replaces newer typing',async t=>{
  let offline=true
  const lib=setup(t,(cmd,request)=>{
    if (cmd==='lookup_save' && !offline) return receipt(request)
    if (cmd==='save_note') Object.assign(lib.note,{text:request.text,revision:request.base+1})
    throw new Error('回执中断')
  })
  for (const more of [false,true]) {
    offline=true
    const page=await lib.open()
    edit(page,'已提交'+page.revision)
    await page.save()
    lib.draft().tail=['破损']
    const reopened=await lib.open()
    assert.equal(reopened.pending,true)
    await reopened.restore(asText)
    assert.deepEqual(lib.draft().tail,['破损'])
    if (more) edit(reopened,'后续输入')
    offline=false
    await reopened.save()
    assert.equal(reopened.pending,false)
    assert.equal(reopened.reviewTrace,!more)
    if (more) assert.equal(lib.draft().text,'后续输入')
    else {
      assert.deepEqual(lib.draft().changes,['破损'])
      assert.ok((await lib.open()).reviewTrace)
    }
    await reopened.discard()
  }
  assert.equal(lib.writes.length,2)
})

test('desktop: a failed draft removal keeps the recovery choice and permits another attempt',async t=>{
  let fail=true
  const lib=setup(t,assert.fail,draft=>{
    if (draft===null && fail) throw new Error('删除失败')
  })
  const page=await lib.open()
  edit(page,'尚未保存')
  await page.flush()
  const reopened=await lib.open()
  await assert.rejects(reopened.discard(),/无法清除/)
  assert.equal(reopened.recovery.text,'尚未保存')
  assert.equal(lib.draft().text,'尚未保存')
  fail=false
  await reopened.discard()
  assert.equal(lib.draft(),undefined)
  assert.equal(lib.writes.length,0)
})

test('desktop: an unreadable slot is not erased or overwritten by a later flush',async t=>{
  setup(t,assert.fail)
  const writes=[]
  const page=await openDocument('home','scratch',{async drafts(_library,_id,value){
    if (value===undefined) throw new Error('读取中断')
    writes.push(value)
  }})
  assert.match(page.error,/无法读取/)
  await page.flush()
  edit(page,'只在内存中的文字')
  await page.flush()
  assert.equal(page.draftSaved,false)
  assert.equal(page.dirty,true)
  assert.equal(page.text,'只在内存中的文字')
  assert.deepEqual(writes,[])
})

test('desktop: later reads reopen failed or closed draft storage without overwriting an unread slot',async t=>{
  setup(t,assert.fail)
  const previous=Object.getOwnPropertyDescriptor(globalThis,'indexedDB')
  const requests=[]
  Object.defineProperty(globalThis,'indexedDB',{configurable:true,value:{
    open(){const request={};requests.push(request);return request},
  }})
  t.after(()=>{
    if (previous) Object.defineProperty(globalThis,'indexedDB',previous)
    else delete globalThis.indexedDB
  })
  let writes=0
  function connected(request) {
    const db=request.result={
      close(){this.closed=true},
      transaction(_store,mode){
        if (mode!=='readonly') writes++
        const tx={objectStore:()=>({get:()=>({result:{revision:1,text:'原草稿',assets:[]}})})}
        queueMicrotask(()=>tx.oncomplete())
        return tx
      },
    }
    request.onsuccess()
    return db
  }
  const open=()=>openDocument('home','scratch')
  const first=open()
  requests[0].error=new Error('存储暂不可用')
  requests[0].onerror()
  const unread=await first
  assert.match(unread.error,/无法读取/)
  const blocked=open()
  requests[1].onblocked()
  assert.match((await blocked).error,/无法读取/)
  const next=open()
  const db=connected(requests[2])
  assert.equal(connected(requests[1]).closed,true)
  assert.equal((await next).recovery.text,'原草稿')
  edit(unread,'新输入')
  assert.equal(await unread.flush(),false)
  assert.equal(unread.text,'新输入')
  assert.equal(writes,0)
  assert.equal((await open()).recovery.text,'原草稿')
  db.onclose()
  const again=open()
  const reopened=connected(requests[3])
  assert.equal((await again).recovery.text,'原草稿')
  reopened.onversionchange()
  assert.equal(reopened.closed,true)
  const last=open()
  const current=connected(requests[4])
  assert.equal((await last).recovery.text,'原草稿')
  current.onclose()
})
