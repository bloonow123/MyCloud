import assert from 'node:assert/strict'
import { before, after } from 'node:test'
import { resolve, extname } from 'node:path'
import { build } from 'vite'
import vue from '@vitejs/plugin-vue'
import { chromium } from 'playwright-core'

let browser
const outputs=new Map()
before(async()=>{
  const root=resolve(import.meta.dirname,'..')
  const input=resolve(root,'tests/editor-entry.mjs')
  const {output}=await build({
    root,configFile:false,publicDir:false,logLevel:'silent',
    plugins:[vue(),{
      name:'editor-test',
      resolveId(id) { if (id===input) return input },
      load(id) {
        if (id===input) return [
          "import {createApp} from 'vue'",
          "import {Quasar} from 'quasar'",
          "import Fixture from './editor-fixture.vue'",
          "createApp(Fixture).use(Quasar).mount('#app')",
        ].join('\n')
      },
    }],
    build:{write:false,rolldownOptions:{input,output:{entryFileNames:'editor.js'}}},
  })
  let html='<!doctype html><meta charset="utf-8"><div id="app"></div><script type="module" src="/editor.js"></script>'
  for (const asset of output) {
    outputs.set('/'+asset.fileName,asset.type==='chunk'?asset.code:asset.source)
    if (asset.fileName.endsWith('.css')) html+='<link rel="stylesheet" href="/'+asset.fileName+'">'
  }
  outputs.set('/',html)
  browser=await chromium.launch()
})
after(()=>browser?.close())

export const content=p=>p.locator('.cm-content:visible')
export const clean=p=>p.locator('.status').filter({hasText:'已保存'}).waitFor()
export const dirty=p=>p.locator('.status').filter({hasText:'未保存'}).waitFor()
export const pixel='iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+yD9sAAAAASUVORK5CYII='

// Mount the production editor, context menu and typography dialog. Only storage
// and shell navigation are replaced, so the keyboard tests don't depend
// on a particular version of the workspace IPC.
export async function writing(t,first={},second={},size={width:1360,height:960}) {
  const p=await browser.newPage({viewport:size,reducedMotion:'reduce'})
  const notes={a:{text:'',...first},b:{text:'',...second}}
  const errors=[],saved=[],images=[]
  const types={'.css':'text/css','.woff2':'font/woff2','.js':'text/javascript','.svg':'image/svg+xml'}
  p.setDefaultTimeout(5000)
  p.on('pageerror',e=>errors.push(e.message))
  t.after(async()=>{await p.close();assert.deepEqual(errors,[])})
  await p.route('**/*',route=>{
    const url=new URL(route.request().url())
    if (url.hostname!=='editor.invalid' || !outputs.has(url.pathname)) {
      errors.push('unexpected request: '+url.href)
      return route.abort()
    }
    return route.fulfill({body:outputs.get(url.pathname),contentType:types[extname(url.pathname)]??'text/html'})
  })
  await p.exposeFunction('saveText',(id,text)=>{notes[id].text=text;saved.push(text)})
  await p.exposeFunction('insertImage',name=>{images.push(name);return '甲.assets/'+name})
  await p.exposeFunction('openNotes',()=>notes)
  await p.addInitScript(data=>{
    window.pixel=data
    window.__TAURI_INTERNALS__={invoke:async cmd=>{
      if (cmd==='list_fonts') return ['Consolas','Microsoft YaHei','SimSun','霞鹜文楷等宽']
      throw new Error(cmd)
    }}
  },pixel)
  await p.goto('https://editor.invalid/')
  await content(p).waitFor()
  const click=name=>p.getByRole('button',{name,exact:true}).click()
  const reload=async()=>{ await p.reload(); await content(p).waitFor() }
  return {p,click,notes,saved,images,reload}
}
