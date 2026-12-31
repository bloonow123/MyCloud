import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import { resolve } from 'node:path'
import { build } from 'vite'
import vue from '@vitejs/plugin-vue'
import { chromium } from 'playwright-core'

// Standalone dialog test with mocked Tauri commands. The Rust integration
// tests exercise real Git, two worktrees and a temporary bare remote.
let browser, js, css
before(async()=>{
  const root=resolve(import.meta.dirname,'..')
  const input=resolve(root,'tests/git-entry.mjs')
  const {output}=await build({
    root,configFile:false,publicDir:false,logLevel:'silent',
    plugins:[vue(),{
      name:'git-dialog-test',
      resolveId(id){if (id===input) return id},
      load(id){
        if(id===input) return [
          "import {createApp,h,ref} from 'vue'",
          "import 'quasar/dist/quasar.css'",
          "import '../src/style.css'",
          "import '../src/desktop/theme.css'",
          "import Git from '../src/desktop/GitDialog.vue'",
          "const count=ref(window.dirty), open=ref(true)",
          "async function saveAll(){count.value=0;return true}",
          "createApp({render:()=>open.value?h(Git,{session:'lab',dirtyCount:count.value,saveAll,onChanged:()=>window.rescans++,onClose:()=>open.value=false}):null}).mount('#app')",
        ].join('\n')
      },
    }],
    build:{write:false,cssCodeSplit:false,rolldownOptions:{input,output:{format:'iife'}}},
  })
  js=output.find(a=>a.type==='chunk').code
  css=output.find(a=>a.fileName.endsWith('.css')).source
  browser=await chromium.launch()
})
after(async()=>browser?.close())

async function workspace(t,{initialized=true,dirty=0,changed=true}={}){
  const p=await browser.newPage({viewport:{width:820,height:540}})
  const errors=[]
  p.on('pageerror',e=>errors.push(e.message))
  t.after(async()=>{await p.close();assert.deepEqual(errors,[])})
  p.setDefaultTimeout(4000)
  await p.route('**/*',r=>r.abort())
  await p.setContent('<!doctype html><meta charset="utf-8"><div id="app"></div>')
  await p.addStyleTag({content:css})
  await p.evaluate(({initialized,dirty,changed})=>{
    window.dirty=dirty
    window.rescans=0
    window.requests=[]
    const state=window.gitStatus={
      initialized,branch:'main',head:'1234',remote:initialized?'origin':'',target:'main',
      url:initialized?'https://example.invalid/notes.git':'',ahead:1,behind:0,blocked:false,remoteIssue:null,token:'one',
      changes:changed?[
        {path:'数学/甲.md',code:'.M',selectable:true},
        {path:'不选.md',code:'??',selectable:true},
        {path:'待核.md',code:'MM',selectable:false},
      ]:[],
    }
    window.__TAURI_INTERNALS__={async invoke(command,{session,request}){
      if(command!=='git_operation'||session!=='lab') throw new Error('unexpected IPC')
      window.requests.push(request)
      if(request.action==='status') return structuredClone(state)
      if(request.action==='diff') return {diff:'@@ -1 +1 @@\n-内容\n+新内容 <script>'}
      if(request.action==='init') state.initialized=true
      if(request.action==='connect'){state.remote='origin';state.url=request.url}
      if(request.action==='commit'){
        state.changes=state.changes.filter(c=>!request.files.some(f=>f.path===c.path))
        return request.push ? {message:'本地提交已成功，推送未确认。',warning:true} : {message:'已提交所选文件。',warning:false}
      }
      if(request.action==='pull'&&window.rescans) throw '分支已分叉'
      return {message:'完成',warning:false}
    }}
  },{initialized,dirty,changed})
  await p.addScriptTag({content:js})
  await p.getByRole('dialog',{name:'Git 版本管理'}).waitFor()
  const button=name=>p.getByRole('button',{name,exact:true})
  const requests=()=>p.evaluate(()=>window.requests.filter(r=>r.action!=='status'))
  return {p,button,requests}
}

test('Git: initialize and link only on request; never fetch or push on open',async t=>{
  const {p,button,requests}=await workspace(t,{initialized:false,changed:false})
  assert.deepEqual(await requests(),[])
  await button('初始化仓库').click()
  await p.getByLabel('Git 远端地址').fill('https://example.invalid/a.git')
  await button('关联远端').click()
  await button('检查远端').waitFor()
  assert.deepEqual(await requests(),[{action:'init'},{action:'connect',token:'one',url:'https://example.invalid/a.git'}])
  await p.keyboard.press('Escape')
  await p.getByRole('dialog').waitFor({state:'detached'})
})

test('Git: show literal diff, protect partial staging and require the saved-only choice',async t=>{
  const {p,button,requests}=await workspace(t,{dirty:1})
  const box=p.getByRole('checkbox',{name:'提交 数学/甲.md'})
  await box.check()
  assert.equal(await p.getByRole('checkbox',{name:'提交 待核.md'}).isDisabled(),true)
  await p.getByRole('button',{name:/数学\/甲/}).click()
  await p.getByText('+新内容 <script>').waitFor()
  await p.getByLabel('提交说明').fill('只改一篇')
  await button('提交').click()
  await button('取消').click()
  assert.deepEqual((await requests()).map(x=>x.action),['diff'])
  await button('提交').click()
  await button('仅提交已保存内容').click()
  await p.getByText('已提交所选文件。').waitFor()
  assert.deepEqual((await requests()).at(-1),{action:'commit',token:'one',files:[{path:'数学/甲.md',code:'.M'}],message:'只改一篇',push:false})
  assert.equal(await p.getByLabel('提交说明').inputValue(),'')
  assert.equal(await button('快进拉取').isDisabled(),true)
})

test('Git: a refresh never carries a selection from a modification to a deletion',async t=>{
  const {p,button}=await workspace(t)
  await p.getByRole('checkbox',{name:'选择全部可提交文件'}).check()
  await p.evaluate(()=>window.gitStatus.changes[0].code='.D')
  await button('刷新 Git 状态').click()
  await p.getByText('删除',{exact:true}).waitFor()
  assert.equal(await p.getByLabel('提交 数学/甲.md').isChecked(),false)
  assert.equal(await p.getByLabel('提交 不选.md').isChecked(),true)
})

test('Git: a deletion becomes unselectable if a local copy reappears without a status code change',async t=>{
  const {p,button,requests}=await workspace(t)
  await p.evaluate(()=>window.gitStatus.changes[0].code='D.')
  await button('刷新 Git 状态').click()
  await p.getByText('删除',{exact:true}).waitFor()
  const box=p.getByLabel('提交 数学/甲.md')
  await box.check()
  await p.evaluate(()=>window.gitStatus.changes[0].selectable=false)
  await button('刷新 Git 状态').click()
  await p.getByText('待核对',{exact:true}).waitFor()
  await p.getByText(/无法确认已从磁盘删除.*外部 Git/).waitFor()
  assert.equal(await box.isChecked(),false)
  assert.equal(await box.isDisabled(),true)
  assert.equal(await p.getByRole('button',{name:/数学\/甲/}).isDisabled(),true)
  await p.getByLabel('选择全部可提交文件').check()
  await p.getByLabel('提交说明').fill('仅提交可确认的文件')
  await button('提交').click()
  await p.getByText('已提交所选文件。').waitFor()
  assert.deepEqual((await requests()).at(-1).files,[{path:'不选.md',code:'??'}])
})

test('Git: the first pull explains the empty directory rule and remains available for an empty clone',async t=>{
  const {p,button,requests}=await workspace(t,{changed:false})
  await p.evaluate(()=>window.gitStatus.head='')
  await button('刷新 Git 状态').click()
  await p.getByText(/首次拉取.*\.git.*被忽略的文件/).waitFor()
  await button('快进拉取').click()
  assert.deepEqual(await requests(),[{action:'pull',token:'one'}])
})

test('Git: save all then review; commit succeeds even if remote push is refused',async t=>{
  const {p,button,requests}=await workspace(t,{dirty:2})
  await p.getByRole('checkbox',{name:'选择全部可提交文件'}).check()
  await p.getByLabel('提交说明').fill('本机修改')
  await button('提交并推送').click()
  await button('保存全部后重新核对').click()
  assert.deepEqual(await requests(),[])
  await button('提交并推送').click()
  await button('确认提交并推送').click()
  await p.getByRole('alert').filter({hasText:'本地提交已成功'}).waitFor()
  const sent=await requests()
  assert.equal(sent.length,1)
  assert.deepEqual(sent[0].files,[{path:'数学/甲.md',code:'.M'},{path:'不选.md',code:'??'}])
  assert.equal(sent[0].push,true)
  assert.equal(await button('提交并推送').isDisabled(),true)
  await button('推送').click()
  await button('确认推送').click()
  assert.equal((await requests()).at(-1).action,'push')
})

test('Git: pull rejects dirty editors and requests a rescan even after failure',async t=>{
  const {p,button,requests}=await workspace(t,{dirty:1,changed:false})
  assert.equal(await button('快进拉取').isDisabled(),true)
  await button('保存全部').click()
  await button('快进拉取').click()
  await button('快进拉取').click()
  await p.getByText('分支已分叉').waitFor()
  assert.equal(await p.evaluate(()=>window.rescans),2)
  assert.deepEqual((await requests()).map(r=>r.action),['pull','pull'])
})
