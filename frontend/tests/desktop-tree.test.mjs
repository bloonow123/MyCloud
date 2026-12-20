import assert from 'node:assert/strict'
import test from 'node:test'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { useDesktopTree } from '../src/desktop/tree.ts'

const create={action:'create',title:'新页',parent:'root'}
const page=(id,parent=null,position=0)=>({id,parent,position,title:id,revision:1})
const snapshot={library:'a',treeVersion:1,notes:[page('root')]}
const updated={...snapshot,treeVersion:2,notes:[page('root'),page('new','root')]}
const receipt=({library,requestId,base,action,id})=>({library,requestId,action,id:id??'new',treeVersion:base+1})

async function setup(t,handle,initial=snapshot,beforePurgeRetry) {
  const storage=new Map()
  globalThis.window={}
  const previous=Object.getOwnPropertyDescriptor(globalThis,'localStorage')
  Object.defineProperty(globalThis,'localStorage',{configurable:true,value:{
    getItem:key=>storage.get(key)??null,
    setItem:(key,value)=>storage.set(key,value),
    removeItem:key=>storage.delete(key),
  }})
  t.after(()=>{
    clearMocks()
    delete globalThis.window
    if (previous) Object.defineProperty(globalThis,'localStorage',previous)
    else delete globalThis.localStorage
  })
  const writes=[]
  mockIPC((cmd,args)=>{
    if (cmd==='change_tree') {
      const [record]=storage.values()
      assert.deepEqual(JSON.parse(record).command,args.request)
      writes.push(structuredClone(args.request))
    }
    return handle(cmd,args.request)
  })
  const tree=useDesktopTree(beforePurgeRetry)
  await tree.attach(initial)
  return {tree,writes,storage}
}

test('desktop tree: lost acknowledgement checks the original library and never creates twice',async t=>{
  const {tree,writes,storage}=await setup(t,(cmd,request)=>{
    if (cmd==='change_tree') throw {kind:'unknown',message:'确认丢失'}
    if (cmd==='lookup_tree') return receipt(request)
    return updated
  })
  assert.equal(await tree.submit(create),undefined)
  assert.ok(tree.pending.value)
  await tree.attach({...snapshot,library:'b'})
  assert.equal(tree.pending.value,undefined)
  assert.equal(storage.size,1)
  const reopened=useDesktopTree()
  await reopened.attach(updated)
  assert.deepEqual(reopened.path('new').map(item=>item.id),['root','new'])
  assert.equal(reopened.pending.value,undefined)
  assert.equal(storage.size,0)
  assert.equal(writes.length,1)
})

test('desktop tree: retry requires a second lookup and sends the original request only',async t=>{
  let attempts=0, checks=0
  const {tree,writes}=await setup(t,(cmd,request)=>{
    if (cmd==='read_tree') return updated
    if (cmd==='lookup_tree') { checks++; return null }
    if (!attempts++) throw new Error('断开')
    return receipt(request)
  })
  await tree.submit(create)
  await tree.attach(snapshot)
  assert.equal(tree.retry.value,true)
  await tree.submit({...create,title:'其他页面'})
  assert.equal(writes.length,1)
  const result=await tree.submit()
  assert.equal(result.id,'new')
  assert.deepEqual(writes[1],writes[0])
  assert.equal(checks,2)
  assert.equal(tree.pending.value,undefined)
})

test('desktop tree: guard a purge retry only after looking up the original receipt',async t=>{
  let confirmed=false, checks=0
  const {tree,writes}=await setup(t,(cmd,request)=>{
    if(cmd==='change_tree') throw new Error('断开')
    if(cmd==='lookup_tree') return confirmed ? receipt(request) : null
    return updated
  },snapshot,async (library,id)=>{
    checks++
    assert.equal(library,'a')
    assert.equal(id,'trashed')
    throw new Error('另有本机草稿')
  })
  await tree.submit({action:'purge',id:'trashed',revision:2,token:'tok'})
  await tree.submit()
  assert.equal(tree.retry.value,true)
  await tree.submit()
  assert.equal(tree.warning.value,'另有本机草稿')
  assert.ok(tree.pending.value)
  confirmed=true
  await tree.submit()
  assert.equal(checks,1)
  assert.equal(writes.length,1)
  assert.equal(tree.pending.value,undefined)
})

test('desktop tree: the last page can be removed, reconciled and restored from an empty active tree',async t=>{
  let current={...snapshot,treeVersion:2,notes:[]}
  const {tree,writes,storage}=await setup(t,(cmd,request)=>{
    if (cmd==='read_tree') return current
    if (cmd==='change_tree' && request.action==='delete') throw new Error('丢失确认')
    return receipt(request)
  })
  await tree.submit({action:'delete',id:'root',parent:null,revision:1,token:'checked'})
  assert.ok(tree.pending.value)
  await tree.submit()
  assert.equal(tree.pending.value,undefined)
  assert.equal(tree.notes.value.length,0)
  assert.equal(storage.size,0)
  current={...snapshot,treeVersion:3}
  const result=await tree.submit({action:'restore',id:'root',parent:null,title:'root'})
  assert.equal(result.id,'root')
  assert.equal(writes.length,2)
})

test('desktop tree: extraction receipts identify the new child, never the original page',async t=>{
  const {tree}=await setup(t,(cmd,request)=>cmd==='read_tree'?updated:receipt({...request,id:'new'}))
  const change={action:'extract',id:'root',revision:1,title:'提取',start:0,token:'checked'}
  assert.equal((await tree.submit(change)).id,'new')
  mockIPC((_cmd,{request})=>receipt(request))
  await tree.submit(change)
  assert.ok(tree.pending.value)
  assert.match(tree.warning.value,/凭据/)
})

test('desktop tree: a rejected lookup or damaged command cannot clear an unresolved write',async t=>{
  const {tree,storage,writes}=await setup(t,()=>{ throw {kind:'rejected',message:'无法核实'} })
  await assert.rejects(tree.submit(create),/无法核实/)
  assert.equal(storage.size,0)
  mockIPC(cmd=>{
    if (cmd==='change_tree') throw new Error('结果未知')
    throw {kind:'rejected',message:'查询失败'}
  })
  await tree.submit(create)
  await tree.submit()
  assert.equal(tree.retry.value,false)
  assert.ok(tree.pending.value)
  const [[key,value]]=storage
  const record=JSON.parse(value)
  record.command.title='损坏的标题'
  storage.set(key,JSON.stringify(record))
  mockIPC(()=>{ writes.push('unexpected') })
  await tree.attach(snapshot)
  assert.match(tree.warning.value,/损坏/)
  assert.ok(tree.pending.value)
  assert.equal(writes.length,1)
})

test('desktop tree: a stale version refreshes after rejection and wrong receipts stay pending',async t=>{
  let reject=true
  const {tree,storage}=await setup(t,(cmd,request)=>{
    if (cmd==='read_tree') return updated
    if (reject) throw {kind:'rejected',message:'页面树已变化'}
    return {...receipt(request),requestId:'另一个请求'}
  })
  await assert.rejects(tree.submit(create),/页面树已变化/)
  assert.equal(tree.version.value,2)
  assert.equal(storage.size,0)
  reject=false
  await tree.submit({...create,title:'不同页面'})
  assert.ok(tree.pending.value)
  assert.match(tree.warning.value,/凭据/)
})

test('desktop tree: sibling order only uses children under the selected parent',async t=>{
  const notes=[page('root'),page('a','root'),page('b','root',1),page('nested','b'),page('c','root',2)]
  const {tree,writes}=await setup(t,(cmd,request)=>{
    if (cmd==='read_tree') return {...snapshot,treeVersion:2,notes}
    return receipt(request)
  },{...snapshot,notes})
  await tree.reorder('a',-1)
  await tree.reorder('a',1)
  assert.equal(writes.length,1)
  assert.deepEqual(writes[0],{action:'move',id:'a',parent:'root',before:'c',base:1,library:'a',requestId:writes[0].requestId})
})

test('desktop tree: move helper and purge receipt reconcile cleanly',async t=>{
  const notes=[page('a'),page('b')]
  let current={...snapshot,treeVersion:1,notes}
  let dropFirstPurge=true
  const {tree,writes,storage}=await setup(t,(cmd,request)=>{
    if (cmd==='read_tree') return current
    if (cmd==='change_tree' && request.action==='move') {
      current={...snapshot,treeVersion:2,notes:[page('b'),page('a')]}
      return receipt(request)
    }
    if (cmd==='change_tree' && request.action==='purge') {
      current={...snapshot,treeVersion:3,notes:[page('b'),page('a')]}
      if (dropFirstPurge) { dropFirstPurge=false; throw {kind:'unknown',message:'回执丢失'} }
      return receipt(request)
    }
    if (cmd==='lookup_tree') return receipt(request)
    return current
  },current)
  await tree.move('b',null,'a')
  assert.equal(writes.length,1)
  assert.deepEqual(writes[0],{action:'move',id:'b',parent:null,before:'a',base:1,library:'a',requestId:writes[0].requestId})
  assert.deepEqual(tree.notes.value.map(n=>n.id),['b','a'])
  assert.equal(await tree.submit({action:'purge',id:'trashed',revision:2,token:'tok'}),undefined)
  assert.ok(tree.pending.value)
  const reconciled=await tree.submit()
  assert.equal(reconciled.id,'trashed')
  assert.equal(tree.pending.value,undefined)
  assert.equal(storage.size,0)
})

test('desktop tree: setIsland submits island action and reconciles lost receipt cleanly',async t=>{
  let notes=[{...page('root'),island:false},{...page('child','root'),island:false}]
  let current={...snapshot,treeVersion:1,notes}
  let dropOnce=true
  const {tree,writes,storage}=await setup(t,(cmd,request)=>{
    if (cmd==='read_tree') return current
    if (cmd==='change_tree' && request.action==='island') {
      notes=[{...page('root'),island:true},{...page('child','root'),island:request.pinned}]
      current={...snapshot,treeVersion:request.base+1,notes}
      if (dropOnce) { dropOnce=false; throw {kind:'unknown',message:'回执丢失'} }
      return receipt(request)
    }
    if (cmd==='lookup_tree') return receipt(request)
    return current
  },current)
  assert.equal(await tree.setIsland('child',true),undefined)
  assert.equal(writes.length,1)
  assert.deepEqual(writes[0],{action:'island',id:'child',pinned:true,base:1,library:'a',requestId:writes[0].requestId})
  assert.ok(tree.pending.value)
  const reconciled=await tree.submit()
  assert.equal(reconciled.id,'child')
  assert.equal(tree.pending.value,undefined)
  assert.equal(storage.size,0)
  assert.equal(tree.byId.value.get('root').island,true)
  assert.equal(tree.byId.value.get('child').island,true)
})
