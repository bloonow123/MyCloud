import assert from 'node:assert/strict'
import test from 'node:test'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { desktopLibrary } from '../src/desktop/api.ts'

import { useDesktopPoints } from '../src/desktop/points.ts'

const merge={action:'merge',id:'from',target:'to',token:'checked'}
const result=command=>({requestId:command.requestId,id:command.target,action:'merge',version:command.base+1})

function setup(t,handle) {
  const storage=new Map()
  const previous=Object.getOwnPropertyDescriptor(globalThis,'localStorage')
  globalThis.window={}
  Object.defineProperty(globalThis,'localStorage',{configurable:true,value:{
    getItem:key=>storage.get(key)??null,
    setItem:(key,value)=>storage.set(key,value),
    removeItem:key=>storage.delete(key),
  }})
  t.after(()=>{
    clearMocks()
    desktopLibrary.value=''
    delete globalThis.window
    if (previous) Object.defineProperty(globalThis,'localStorage',previous)
    else delete globalThis.localStorage
  })
  desktopLibrary.value='home'
  const writes=[]
  mockIPC(async (cmd,{library,op,args})=>{
    assert.equal(cmd,'knowledge')
    if (op==='points.change') {
      writes.push(structuredClone(args))
      assert.deepEqual(JSON.parse(storage.get('mycloud:desktop:points:'+library)).command,args)
    }
    const data=await handle(op,args)
    return {library,...data}
  })
  const outcomes=[]
  const points=useDesktopPoints('home',(library,result)=>outcomes.push([library,result]))
  return {writes,storage,points,outcomes}
}

test('desktop points: a lost merge receipt survives reopening without publishing twice',async t=>{
  const {points,writes,storage}=setup(t,(op,args)=>{
    if (op==='points.change') throw '回执丢失'
    if (op==='points.lookup') return result(args)
    return {redirects:{},detached:[],points:[{id:'to'}],version:3}
  })
  await points.submit(merge,1)
  assert.ok(points.pending.value)
  assert.equal(useDesktopPoints('other').pending.value,undefined)
  const reopened=useDesktopPoints('home')
  assert.equal((await reopened.submit()).id,'to')
  assert.ok(reopened.byId.value.has('to'))
  assert.equal(storage.has('mycloud:desktop:points:home'),false)
  assert.equal(storage.get('mycloud:receipt:home:points'),writes[0].requestId)
  assert.equal(writes.length,1)
  await reopened.submit(merge)
  assert.equal(writes[1].release,writes[0].requestId)
  assert.equal(storage.get('mycloud:receipt:home:points'),writes[0].requestId)
})

test('desktop points: lookup failure and absent receipt require a separate checked retry',async t=>{
  let lookups=0,attempts=0
  const {points,writes,storage,outcomes}=setup(t,(op,args)=>{
    if (op==='points.lookup') {
      if (!lookups++) throw '无法核实'
      return {found:false}
    }
    if (op==='points.list') return {redirects:{},detached:[],points:[],version:2}
    if (!attempts++) throw '回执丢失'
    return {rejected:'原文依据已变化'}
  })
  await points.submit(merge,1)
  await points.submit()
  assert.ok(points.pending.value)
  assert.equal(points.retry.value,false)
  await points.submit()
  assert.equal(points.retry.value,true)
  assert.equal(writes.length,1)
  await assert.rejects(points.submit(),/原文依据已变化/)
  assert.equal(lookups,3)
  assert.equal(storage.size,0)
  assert.deepEqual(writes[0],writes[1])
  assert.deepEqual(outcomes,[['home','unknown']])
})

test('desktop points: late read of an earlier binding at the same version cannot replace a newer one',async t=>{
  const delayed=Promise.withResolvers()
  const {points}=setup(t,()=>delayed.promise)
  const old=points.refresh()
  mockIPC(()=>({library:'home',version:2,redirects:{},detached:[],points:[{id:'a',binding:{revision:3}}]}))
  await points.refresh()
  delayed.resolve({version:2,redirects:{},detached:[],points:[{id:'a',binding:{revision:1}}]})
  await old
  assert.equal(points.byId.value.get('a').binding.revision,3)
})
