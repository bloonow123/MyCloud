import assert from 'node:assert/strict'
import {after,before} from 'node:test'
import {resolve,extname} from 'node:path'
import {chromium} from 'playwright-core'
import {build} from 'vite'
import vue from '@vitejs/plugin-vue'
import {atlasSample} from './atlas-sample.mjs'

let browser
const assets=new Map()
before(async()=>{
  const root=resolve(import.meta.dirname,'..'),input=resolve(root,'tests/map-entry.mjs')
  const {output}=await build({
    root,configFile:false,publicDir:false,logLevel:'silent',
    plugins:[vue(),{
      name:'map-test',
      resolveId(id){ if (id===input) return input },
      load(id){
        if (id===input) return `
          import { createApp, h, shallowReactive } from 'vue'
          import 'quasar/dist/quasar.css'
          import '../src/style.css'
          import '../src/desktop/theme.css'
          import Knowledge from '../src/Knowledge.vue'
          const state=window.mapState=shallowReactive(window.model)
          createApp({render(){return h(Knowledge,{
            ...state,
            onOpen: place=>window.locationRead=place,
            onSearch: full=>window.searchRequest=full,
            onWarn: message=>window.warning=message,
            onBack: ()=>state.visible=false,
          })}}).mount('#app')
        `
      },
    }],
    build:{write:false,rolldownOptions:{input,output:{entryFileNames:'map.js'}}},
  })
  let html='<!doctype html><meta charset="utf-8"><div id="app" style="height:100vh"></div><script type="module" src="/map.js"></script>'
  for (const asset of output) {
    assets.set('/'+asset.fileName,asset.type==='chunk'?asset.code:asset.source)
    if (asset.fileName.endsWith('.css')) html+='<link rel="stylesheet" href="/'+asset.fileName+'">'
  }
  assets.set('/',html)
  browser=await chromium.launch()
})
after(()=>browser?.close())

export async function workspace(t,{points=atlasSample(),todos=[],dirs=[],animated=false,width=1210,height=806}={}) {
  const p=await browser.newPage({viewport:{width,height},reducedMotion:animated?'no-preference':'reduce'})
  if (animated) await p.clock.install()
  const errors=[]
  p.on('pageerror',err=>errors.push(err.message))
  t.after(async()=>{await p.close();assert.deepEqual(errors,[])})
  p.setDefaultTimeout(5000)
  const types={'.js':'text/javascript','.html':'text/html','.css':'text/css','.svg':'image/svg+xml'}
  await p.route('**/*',route=>{
    const url=new URL(route.request().url())
    if (url.hostname!=='map.invalid'||!assets.has(url.pathname)) return route.abort()
    return route.fulfill({body:assets.get(url.pathname),contentType:types[extname(url.pathname)]??'text/html'})
  })
  const folders=new Set(dirs)
  const articles=new Set(points.map(p=>p.path))
  for(const path of articles){
    const parts=path.split('/')
    while (parts.pop() && parts.length) folders.add(parts.join('/'))
  }
  const entries=[
    ...Array.from(folders,path=>({path,dir:true,version:null})),
    ...Array.from(articles,path=>({path,dir:false,version:'v1'})),
  ]
  const library={session:'demo',name:'合成知识库',watching:true,entries,generation:1,errors:[]}
  await p.addInitScript(({library,points,todos})=>{
    window.model={library,points,visible:true,refreshKey:0}
    const disk=window.todoDisk={version:todos.length?'v1':null,items:todos}
    window.__TAURI_INTERNALS__={invoke:async(cmd,args)=>{
      if (args.session!==library.session) throw Error('foreign library')
      switch(cmd) {
        case 'read_todos': return structuredClone(disk)
        case 'write_todos': {
          if (disk.version!==args.version) throw Error('待办已变化')
          disk.items=args.items
          disk.version='new'+(++window.commits)
          return structuredClone(disk)
        }
        case 'locate': {
          const point=window.mapState.points.find(p=>p.path===args.path && p.name===args.point)
          if(!point) throw Error('未找到')
          return {path:args.path,version:'v1',line:point.line,excerpt:'摘录：'+point.name}
        }
        default: throw Error(cmd)
      }
    }}
    window.commits=0
  },{library,points,todos})
  await p.goto('https://map.invalid/')
  const click=name=>p.getByRole('button',{name,exact:true}).click()
  const canvas=p.locator('canvas[data-count="'+(points.length+todos.length)+'"]')
  await canvas.waitFor()
  return {p,click,canvas}
}
