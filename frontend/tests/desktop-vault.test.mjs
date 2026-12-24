import test from 'node:test'
import assert from 'node:assert/strict'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { sameRevision, useVault } from '../src/desktop/vault.ts'

const settings={backupMinutes:1,cleanup:false,keepAuto:5,keepSync:3,upload:'exit',uploadMinutes:60}
const linked={...settings,repo:'owner/notes',branch:'knowledge',enabled:true,automatic:false,lastBackup:null,base:'A',pending:false}
const preview={token:'first',device:'家用电脑',diverged:false,changes:[]}
const incoming={status:linked,incoming:'B',preview}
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

test('desktop vault: default is local only; disabling cancels publication on exit',async t=>{
  const {vault,actions,calls}=setup(t,({action})=>({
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
  await vault.run({action:'disable'})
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
  assert.deepEqual(actions(),['join','status','check'])
  assert.equal(calls.at(-1).library,'second')
})

test('desktop vault: opening checks read-only, editing invalidates a late preview and defers publication',async t=>{
  const first=Promise.withResolvers()
  const {vault,advance,actions}=setup(t,({action})=>{
    if (action==='check') return first.promise
    return {status:{...linked,automatic:true}}
  })
  const opening=vault.attach()
  await new Promise(resolve=>setImmediate(resolve))
  assert.deepEqual(actions(),['status','autoBackup','check'])
  assert.equal(vault.locked.value,false)
  vault.committed()
  first.resolve({...incoming,status:{...linked,automatic:true}})
  await opening
  assert.equal(vault.badge.value,'待重查')
  assert.equal(vault.review.value,undefined)
  await vault.receive()
  await advance(60_000)
  await vault.finish()
  assert.deepEqual(actions(),['status','autoBackup','check','autoBackup'])
})

test('desktop vault: a failed backup survives successful sync and skipped checks until publication',async t=>{
  const status={...linked,automatic:true}
  let fail=true
  const {vault,actions,advance}=setup(t,({action})=>{
    if (action==='autoBackup' && fail) throw Error('磁盘空间不足')
    return {status,backedUp:action==='backup'}
  })
  await vault.attach()
  assert.deepEqual(actions(),['status','autoBackup','check'])
  assert.equal(vault.badge.value,'已同步 · 备份失败')
  assert.match(vault.error.value,/磁盘空间不足/)
  assert.equal(vault.remoteIssue.value,'')
  assert.equal(vault.locked.value,false)
  fail=false
  await advance(60_000)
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
  assert.deepEqual(actions(),['status','check','backup','export','export'])
  assert.deepEqual(loaded,[])
})

test('desktop vault: closed drafts and edits during draft lookup both prevent incoming replacement',async t=>{
  let reason='',draft='上次编辑'
  const {vault,actions,loaded}=setup(t,({action})=>action==='sync'
    ? incoming : {status:{...linked,base:'B'},library:target},
    {blocked:()=>reason,draft:async()=>draft})
  await vault.run({action:'sync'})
  assert.equal(vault.remoteIssue.value,'')
  await vault.receive()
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
    if (action==='sync') return incoming
    if (action==='apply') throw '丢失接收回执'
    if (action==='current') {
      if (offline) throw '无法核实'
      return target
    }
    return {status:{...linked,base:'B'}}
  })
  await vault.run({action:'sync'})
  await vault.receive()
  assert.equal(vault.unverified.value,true)
  assert.equal(vault.locked.value,true)
  await vault.run({action:'sync'})
  offline=false
  await vault.recheck()
  assert.equal(vault.locked.value,false)
  assert.deepEqual(loaded,[target])
  assert.deepEqual(actions(),['sync','apply','status','check'])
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
  await advance(15_000)
  await closing
  late.resolve({status:linked,incoming:'B'})
  await syncing
  assert.deepEqual(actions(),['sync'])
  assert.deepEqual(loaded,[])
})

test('desktop vault: no debounce, only changed content uploads on exit or switch; manual suppresses both',async t=>{
  let status=linked
  const {vault,actions,advance}=setup(t,()=>({status}))
  await vault.attach()
  vault.committed()
  await advance(60_000)
  assert.deepEqual(actions(),['status','check'])
  await vault.finish(true)
  await vault.finish(true)
  assert.deepEqual(actions(),['status','check','sync'])
  status={...linked,upload:'manual'}
  await vault.run({action:'settings',...settings,upload:'manual'})
  vault.committed()
  await vault.finish(true)
  await vault.finish()
  assert.deepEqual(actions(),['status','check','sync','settings'])
})

test('desktop vault: timed checks run after local backup, only manual confirmation applies a remote update',async t=>{
  const status={...linked,automatic:true,upload:'timed',uploadMinutes:1}
  const {vault,actions,calls,advance}=setup(t,({action})=>{
    if (action==='sync') return {...incoming,status}
    if (action==='apply') return {library:target,status:{...status,base:'B'}}
    return {status}
  })
  await vault.attach()
  await advance(60_000)
  await advance(60_000)
  assert.deepEqual(actions(),['status','autoBackup','check','autoBackup','sync','autoBackup'])
  assert.equal(vault.badge.value,'待确认')
  await vault.receive()
  assert.deepEqual(calls.at(-1),{action:'apply',library:'home',commit:'B',token:'first',mode:'remote',choices:{}})
  assert.equal(vault.badge.value,'已同步')
})

test('desktop vault: conflict decisions require fresh approval; failed post-merge upload is not a rollback',async t=>{
  const choices={'page:1':'local'}
  const plan={...preview,diverged:true,changes:[{id:'page:1',conflict:true}]}
  const update=Promise.withResolvers()
  let applied=false
  const {vault,actions,calls,loaded}=setup(t,({action})=>{
    if (action==='check') return {...incoming,preview:plan}
    if (action==='preview') return update.promise
    if (action==='apply') {
      assert.equal(vault.locked.value,true)
      applied=true
      return {library:target,status:{...linked,base:'B'},changed:true}
    }
    if (action==='sync') throw '网络中断'
    return {status:applied?{...linked,base:'B'}:linked}
  })
  await vault.attach()
  await vault.receive()
  const editing=vault.run({action:'preview',mode:'merge',commit:'B',token:'first',choices})
  await vault.receive()
  assert.deepEqual(actions(),['status','check','preview'])
  update.resolve({preview:{...plan,token:'second'}})
  await editing
  await vault.receive()
  assert.deepEqual(calls[3],{action:'apply',library:'home',mode:'merge',commit:'B',token:'second',choices})
  assert.deepEqual(actions().slice(-2),['sync','status'])
  assert.equal(vault.status.value.base,'B')
  assert.match(vault.remoteIssue.value,/本机已应用，云端未确认/)
  assert.deepEqual(loaded,[target])
  assert.equal(vault.locked.value,false)
  assert.notEqual(vault.badge.value,'已同步')
})

test('desktop vault: an edit while re-previewing prevents reusing decisions and sending changes',async t=>{
  const refresh=Promise.withResolvers()
  const {vault,actions}=setup(t,({action})=>action==='preview'?refresh.promise:incoming)
  await vault.run({action:'check'})
  const choosing=vault.run({action:'preview',mode:'local',commit:'B',token:'first',choices:{}})
  vault.committed()
  refresh.resolve({preview:{...preview,token:'second'}})
  await choosing
  assert.equal(vault.review.value,undefined)
  await vault.receive()
  await vault.finish()
  assert.deepEqual(actions(),['check','preview'])
})

test('desktop vault: a cleanup warning does not turn a verified snapshot into a backup failure',async t=>{
  const {vault,actions}=setup(t,({action})=>action==='backup'
    ? {status:linked,backedUp:true,warning:'文件占用'}
    : {status:linked})
  await vault.attach()
  await vault.run({action:'backup'})
  assert.equal(vault.backupIssue.value,'')
  assert.equal(vault.cleanupIssue.value,'文件占用')
  assert.equal(vault.badge.value,'清理待检查')
  vault.committed()
  await vault.finish()
  assert.deepEqual(actions(),['status','check','backup','sync'])
})

test('desktop vault: a switch can stop waiting without accepting a late reply for the old library',async t=>{
  const check=Promise.withResolvers()
  let library='home'
  const {vault,actions}=setup(t,req=>{
    if (req.action==='check') return check.promise
    return {status:{...linked,enabled:req.library==='home'}}
  },{current:()=>library})
  const first=vault.attach()
  await new Promise(resolve=>setImmediate(resolve))
  vault.committed()
  const leaving=vault.finish(true)
  vault.skipWait()
  assert.equal(await leaving,'skipped')
  library='work'
  const second=vault.attach()
  check.resolve(incoming)
  await Promise.all([first,second])
  assert.deepEqual(actions(),['status','check','status'])
  assert.equal(vault.review.value,undefined)
  assert.equal(vault.status.value.enabled,false)
  assert.equal(vault.locked.value,false)
})

test('desktop vault: saving during startup still allows an exit upload after a clean remote check',async t=>{
  const check=Promise.withResolvers()
  const {vault,actions}=setup(t,({action})=>action==='check'?check.promise:{status:linked})
  const opening=vault.attach()
  await new Promise(resolve=>setImmediate(resolve))
  vault.committed()
  const leaving=vault.finish()
  check.resolve({status:linked})
  assert.equal(await leaving,'done')
  await opening
  assert.deepEqual(actions(),['status','check','sync'])
})

for (const switching of [true,false]) {
  test('desktop vault: finish sends later edits after confirming an active upload, switching='+switching,async t=>{
    const first=Promise.withResolvers()
    let attempts=0
    const {vault,actions}=setup(t,({action})=>{
      if(action==='sync' && !attempts++) return first.promise
      return {status:linked}
    })
    await vault.attach()
    vault.committed()
    const sending=vault.run({action:'sync'})
    vault.committed()
    const finish=vault.finish(switching)
    first.resolve({status:{...linked,base:'B'},changed:true})
    assert.equal(await finish,'done')
    await sending
    assert.deepEqual(actions(),['status','check','sync','sync'])
    assert.equal(vault.badge.value,'已同步')
  })
}

test('desktop vault: a confirmed retry gets only one catch-up within the same deadline',async t=>{
  const {vault,actions}=setup(t,({action})=>action==='sync'
    ? {status:linked,changed:true}
    : {status:{...linked,pending:true}})
  await vault.attach()
  vault.committed()
  await vault.finish()
  assert.deepEqual(actions(),['status','check','sync','sync'])
  assert.equal(vault.badge.value,'待同步')
})

test('desktop vault: an unknown in-flight push does not start another exit request',async t=>{
  const push=Promise.withResolvers()
  const {vault,actions}=setup(t,({action})=>action==='sync'?push.promise:{status:linked})
  await vault.attach()
  vault.committed()
  const sending=vault.run({action:'sync'})
  vault.committed()
  const leaving=vault.finish()
  push.reject('离线')
  await Promise.all([sending,leaving])
  assert.deepEqual(actions(),['status','check','sync','status'])
  assert.notEqual(vault.badge.value,'已同步')
})

test('desktop vault: exit waits for the current backup before uploading the last save',async t=>{
  const backup=Promise.withResolvers()
  const status={...linked,automatic:true,upload:'timed',uploadMinutes:1}
  let started=false
  const {vault,advance,actions}=setup(t,({action})=>{
    if (action==='autoBackup' && started) return backup.promise
    return {status}
  })
  await vault.attach()
  started=true
  await advance(60_000)
  vault.committed()
  const leaving=vault.finish()
  await new Promise(resolve=>setImmediate(resolve))
  assert.equal(vault.action.value,'autoBackup')
  assert.deepEqual(actions(),['status','autoBackup','check','autoBackup'])
  backup.resolve({status,backedUp:true})
  assert.equal(await leaving,'done')
  assert.deepEqual(actions(),['status','autoBackup','check','autoBackup','sync'])
  assert.equal(vault.badge.value,'已同步')
})

test('desktop vault: a timeout during local backup cancels exit without interrupting the backup or later sync',async t=>{
  const backup=Promise.withResolvers()
  const status={...linked,automatic:true}
  const {vault,actions,advance}=setup(t,({action})=>action==='autoBackup'?backup.promise:{status})
  const opening=vault.attach()
  await new Promise(resolve=>setImmediate(resolve))
  const leaving=vault.finish()
  await advance(15_000)
  assert.equal(await leaving,'cancelled')
  assert.equal(vault.action.value,'autoBackup')
  backup.resolve({status,backedUp:true})
  await opening
  vault.committed()
  await vault.finish()
  assert.deepEqual(actions(),['status','autoBackup','check','sync'])
})

test('desktop vault: a failed startup backup does not skip or race the exit upload',async t=>{
  const backup=Promise.withResolvers()
  const status={...linked,automatic:true}
  const {vault,actions}=setup(t,({action})=>action==='autoBackup'?backup.promise:{status})
  const opening=vault.attach()
  await new Promise(resolve=>setImmediate(resolve))
  vault.committed()
  const leaving=vault.finish()
  backup.reject('空间不足')
  await opening
  assert.equal(await leaving,'done')
  assert.deepEqual(actions(),['status','autoBackup','sync'])
  assert.match(vault.error.value,/空间不足/)
})
