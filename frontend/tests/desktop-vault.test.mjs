import test from 'node:test'
import assert from 'node:assert/strict'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { sameRevision, useVault } from '../src/desktop/vault.ts'

const linked={repo:'owner/notes',branch:'knowledge',enabled:true,automatic:false,lastBackup:null,base:'A',pending:false}
const target={id:'home',name:'本机',treeVersion:1,pages:[]}

function setup(t,handle,host={}) {
  const calls=[],loaded=[],timers=new Map()
  let seq=0
  function timer(run,delay) {
    timers.set(++seq,{run,delay})
    return seq
  }
  globalThis.window={
    setTimeout:timer,clearTimeout:id=>timers.delete(id),
    setInterval:timer,clearInterval:id=>timers.delete(id),
  }
  t.after(()=>{clearMocks();delete globalThis.window})
  let current='home'
  const vault=useVault({
    current:()=>current,
    blocked:()=>'',paused:()=>false,
    draft:async()=>undefined,beforeJoin:async()=>{},
    load:async selected=>{current=selected.id;loaded.push(selected)},
    ...host,
  })
  mockIPC(async(cmd,args)=>{
    if (cmd==='current_library') return handle({action:'current'})
    assert.equal(cmd,'vault')
    calls.push(args.request)
    return handle(args.request)
  })
  async function advance(delay) {
    const firing=[...timers.values()].filter(task=>task.delay===delay)
    assert.equal(firing.length,1)
    firing[0].run()
    await new Promise(resolve=>setImmediate(resolve))
  }
  return {vault,loaded,calls,timers,advance,actions:()=>calls.map(request=>request.action)}
}

test('desktop vault: default is local only; disabling cancels an already queued sync',async t=>{
  const {vault,actions,calls,timers}=setup(t,({action})=>({
    status:{...linked,enabled:!['status','disable'].includes(action)},
  }))
  await vault.attach()
  vault.committed()
  assert.deepEqual(actions(),['status'])
  await vault.run({action:'connect',repo:'owner/notes',branch:'knowledge'})
  assert.deepEqual(actions(),['status','connect','sync'])
  assert.equal(vault.badge.value,'已同步')
  assert.deepEqual(calls[2],{action:'sync',library:'home'})
  vault.committed()
  const queued=[...timers.values()].find(task=>task.delay===20_000)
  assert.ok(queued)
  await vault.run({action:'disable'})
  assert.ok(![...timers.values()].includes(queued))
  queued.run()
  vault.committed()
  await vault.finish()
  assert.deepEqual(actions(),['status','connect','sync','disable'])
})

test('desktop vault: content changes, removed pages and unrelated workspaces invalidate tab reuse',()=>{
  const opened=new Map([['same',{revision:3}],['changed',{revision:1}],['removed',{revision:1}]])
  const next={...target,pages:[{id:'same',revision:3},{id:'changed',revision:2},{id:'new',revision:1}]}
  assert.deepEqual([...sameRevision('home',opened,next)],['same'])
  assert.equal(sameRevision('other',opened,next).size,0)
})

test('desktop vault: an unknown join reloads the actual selected library instead of creating a second copy',async t=>{
  let failed=true
  const joined={...target,id:'second'}
  const {vault,calls,actions,loaded}=setup(t,({action})=>{
    if (action==='join') throw '丢失接入回执'
    if (action==='current') {
      if (failed) throw '读取当前库失败'
      return joined
    }
    return {status:linked}
  })
  await vault.run({action:'join',repo:'owner/notes',branch:'knowledge'})
  assert.equal(vault.unverified.value,true)
  assert.equal(vault.locked.value,true)
  assert.deepEqual(loaded,[])
  failed=false
  await vault.recheck()
  assert.equal(vault.locked.value,false)
  assert.deepEqual(loaded,[joined])
  assert.deepEqual(actions(),['join','status','sync'])
  assert.equal(calls.at(-1).library,'second')
})

test('desktop vault: automatic backup and queued commits are independent of a late remote receipt',async t=>{
  const first=Promise.withResolvers()
  let count=0
  const {vault,advance,actions}=setup(t,({action})=>{
    if (action==='sync' && !count++) return first.promise
    return {status:{...linked,automatic:true}}
  })
  const opening=vault.attach()
  await new Promise(resolve=>setImmediate(resolve))
  assert.deepEqual(actions(),['status','autoBackup','sync'])
  assert.equal(vault.locked.value,false)
  vault.committed()
  vault.committed()
  first.resolve({status:{...linked,automatic:true}})
  await opening
  assert.equal(vault.badge.value,'待同步')
  await advance(20_000)
  assert.equal(vault.badge.value,'已同步')
  await advance(30*60_000)
  assert.deepEqual(actions(),['status','autoBackup','sync','sync','autoBackup'])
})

test('desktop vault: a failed backup survives successful sync and skipped checks until publication',async t=>{
  const status={...linked,automatic:true}
  let fail=true
  const {vault,actions,advance}=setup(t,({action})=>{
    if (action==='autoBackup' && fail) throw Error('磁盘空间不足')
    return {status,backedUp:action==='backup'}
  })
  await vault.attach()
  assert.deepEqual(actions(),['status','autoBackup','sync'])
  assert.equal(vault.badge.value,'已同步 · 备份失败')
  assert.match(vault.error.value,/磁盘空间不足/)
  assert.equal(vault.remoteIssue.value,'')
  assert.equal(vault.locked.value,false)
  fail=false
  await advance(30*60_000)
  await vault.run({action:'status'})
  assert.match(vault.backupIssue.value,/磁盘空间不足/)
  await vault.run({action:'backup'})
  assert.equal(vault.error.value,'')
  assert.equal(vault.badge.value,'已同步')
})

test('desktop vault: exporting a reading copy never confirms a backup or sends local changes',async t=>{
  let cancel=true
  const {vault,actions,loaded}=setup(t,({action})=>{
    if (action==='backup') throw new Error('磁盘空间不足')
    if (action==='export') return cancel?{cancelled:true}:{message:'已导出'}
    return {status:linked}
  })
  await vault.attach()
  vault.committed()
  await vault.run({action:'backup'})
  await vault.run({action:'export'})
  assert.equal(vault.message.value,'')
  cancel=false
  await vault.run({action:'export'})
  assert.equal(vault.message.value,'已导出')
  assert.match(vault.backupIssue.value,/磁盘空间不足/)
  assert.equal(vault.status.value.lastBackup,null)
  assert.equal(vault.status.value.base,'A')
  assert.deepEqual(actions(),['status','sync','backup','export','export'])
  assert.deepEqual(loaded,[])
})

test('desktop vault: closed drafts and edits during draft lookup both prevent incoming replacement',async t=>{
  let reason='',draft='上次编辑'
  const {vault,actions,loaded}=setup(t,({action})=>action==='sync'
    ? {status:linked,incoming:'B'} : {status:{...linked,base:'B'},library:target},
    {blocked:()=>reason,draft:async()=>draft})
  await vault.run({action:'sync'})
  assert.match(vault.remoteIssue.value,/上次编辑/)
  assert.equal(vault.incoming.value,'B')
  draft=undefined
  const waiting=vault.receive()
  reason='有新编辑'
  await waiting
  assert.equal(vault.remoteIssue.value,'有新编辑')
  assert.deepEqual(actions(),['sync'])
  reason=''
  await vault.receive()
  assert.deepEqual(actions(),['sync','apply'])
  assert.deepEqual(loaded,[target])
  assert.equal(vault.incoming.value,'')
})

test('desktop vault: unknown application locks stale editors until local recheck, never reapplies',async t=>{
  let offline=true
  const {vault,actions,loaded}=setup(t,({action})=>{
    if (action==='sync') return {status:linked,incoming:'B'}
    if (action==='apply') throw '丢失接收回执'
    if (action==='current') {
      if (offline) throw '无法核实'
      return target
    }
    return {status:{...linked,base:'B'}}
  })
  await vault.run({action:'sync'})
  assert.equal(vault.unverified.value,true)
  assert.equal(vault.locked.value,true)
  await vault.run({action:'sync'})
  offline=false
  await vault.recheck()
  assert.equal(vault.locked.value,false)
  assert.deepEqual(loaded,[target])
  assert.deepEqual(actions(),['sync','apply','status'])
  assert.equal(vault.incoming.value,'')
})

test('desktop vault: failures and conflicts preserve the original session and permit independent recovery',async t=>{
  let stage=0
  const {vault,actions,calls,loaded}=setup(t,({action})=>{
    if (action==='sync' && !stage++) throw '网络不可用'
    if (action==='sync') return {status:linked,conflict:true}
    if (action==='history') return {history:['B','A']}
    if (action==='recover') return {message:'已恢复为独立库'}
    return {status:{...linked,pending:true}}
  })
  await vault.run({action:'sync'})
  assert.equal(vault.badge.value,'待核对')
  await vault.run({action:'sync'})
  assert.equal(vault.conflict.value,true)
  await vault.run({action:'history'})
  await vault.run({action:'recover',commit:vault.history.value[1]})
  assert.deepEqual(calls.at(-1),{action:'recover',library:'home',commit:'A'})
  await vault.finish()
  assert.deepEqual(actions(),['sync','status','sync','history','recover'])
  assert.deepEqual(loaded,[])
})

test('desktop vault: joining another device waits for local draft confirmation and keeps the previous library on cancel',async t=>{
  let ready=false
  const {vault,actions,loaded}=setup(t,({action})=>action==='join' ? {cancelled:true} : {},
    {beforeJoin:async()=>{if (!ready) throw new Error('暂存失败')}})
  const command={action:'join',repo:'owner/notes',branch:'knowledge'}
  await vault.run(command)
  assert.equal(vault.error.value,'暂存失败')
  assert.deepEqual(actions(),[])
  ready=true
  await vault.run(command)
  assert.deepEqual(actions(),['join'])
  assert.deepEqual(loaded,[])
})

test('desktop vault: exit bounds the wait on a push and does not apply its late result',async t=>{
  const late=Promise.withResolvers()
  const {vault,actions,advance,loaded}=setup(t,()=>late.promise)
  const syncing=vault.run({action:'sync'})
  const closing=vault.finish()
  await advance(2000)
  await closing
  late.resolve({status:linked,incoming:'B'})
  await syncing
  assert.deepEqual(actions(),['sync'])
  assert.deepEqual(loaded,[])
})
