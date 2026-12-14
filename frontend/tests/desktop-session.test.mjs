import test from 'node:test'
import assert from 'node:assert/strict'
import { Text } from '@codemirror/state'
import { mockIPC, clearMocks } from '@tauri-apps/api/mocks'
import { openDocument } from '../src/desktop/document.ts'

const edit=(page,text,asset)=>page.edit(Text.of(text.split('\n')),undefined,asset)
const receipt=({library,id,requestId,base})=>({library,id,requestId,revision:base+1})

// Exercise the same Vue session as WebView2. The backend and the durable
// draft slot are controlled independently to interrupt different save steps.
function setup(t,handle) {
  globalThis.window={setTimeout,clearTimeout}
  t.after(()=>{clearMocks();delete globalThis.window})
  const slots=new Map()
  const writes=[]
  const note={id:'scratch',text:'原文',revision:1,assets:[]}
  async function drafts(library,id,value) {
    const key=library+'/'+id
    if (value===undefined) return structuredClone(slots.get(key))
    if (value===null) slots.delete(key)
    else slots.set(key,structuredClone(value))
  }
  mockIPC(async(cmd,args)=>{
    if (cmd==='read_note') return structuredClone(note)
    if (cmd==='save_note') writes.push(structuredClone(args.request))
    return handle(cmd,args.request)
  })
  return {note,writes,open:(library='home')=>openDocument(library,note.id,drafts),
    draft:()=>slots.get('home/scratch')}
}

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
  assert.equal(lib.writes.length,1)
})
