import assert from 'node:assert/strict'
import { after, before } from 'node:test'
import { extname, resolve } from 'node:path'
import { chromium } from 'playwright-core'
import { build } from 'vite'
import { atlasSample } from './atlas-sample.mjs'

// Exercise the desktop entry with mocked IPC. Keep the bundle in memory so
// UI checks never replace a desktop build in progress.
let browser
const assets=new Map()
before(async()=>{
  const frontend=resolve(import.meta.dirname,'..')
  const {output}=await build({
    configFile:resolve(frontend,'vite.config.ts'),root:resolve(frontend,'desktop'),
    logLevel:'silent',build:{write:false},
  })
  for (const file of output) assets.set('/'+file.fileName,file.type==='chunk'?file.code:file.source)
  browser=await chromium.launch()
})
after(async()=>browser?.close())

export async function workspace(t,{extraPage=false,atlas=false}={}) {
  const p=await browser.newPage({viewport:{width:820,height:540},reducedMotion:'reduce'})
  const errors=[]
  p.on('pageerror',error=>errors.push(error.message))
  t.after(async()=>{await p.close();assert.deepEqual(errors,[])})
  p.setDefaultTimeout(5000)
  const types={'.js':'text/javascript','.html':'text/html','.css':'text/css','.svg':'image/svg+xml'}
  await p.route('**/*',route=>{
    const url=new URL(route.request().url())
    const body=assets.get(url.pathname)
    if (url.hostname!=='desktop.invalid' || body===undefined) return route.abort()
    return route.fulfill({body,contentType:types[extname(url.pathname)]})
  })
  await p.addInitScript(({extraPage,atlas})=>{
    const library='test'
    const pages=atlas?.pages ?? [{id:'a',title:'甲',parent:null,revision:1},{id:'b',title:'乙',parent:'a',revision:1}]
    if (extraPage) pages.push({id:'welcome',title:'示例',parent:null,revision:1})
    const binding={note:'b',title:'乙',kind:'page',revision:1,anchor:null,start:0,end:3,state:'ok'}
    const point={id:'n',name:'精度',description:'',visits:null,binding,references:[]}
    window.__TAURI_INTERNALS__={
      metadata:{currentWindow:{label:'main'}},transformCallback:handler=>handler,
      async invoke(cmd,args){
        if(cmd==='plugin:event|listen' && args.event==='tauri://close-requested') {
          window.requestClose=()=>args.handler({event:args.event,id:1})
        }
        if(cmd.startsWith('plugin:')) return 1
        if(cmd==='current_library') return null
        if(cmd==='select_library' && args.action==='open') return {id:library,name:'样例库',pages,treeVersion:1}
        if(cmd==='read_note') return {id:args.id,text:'# 标题\n\n原文',assets:[],revision:1}
        if(cmd==='read_tree') return {library,notes:pages,treeVersion:1}
        if(cmd==='vault' && args.request.action==='status') return {status:{enabled:false,automatic:false}}
        if(cmd==='knowledge'){
          if(args.op==='visit') return {library}
          if(args.op==='targets') return {library,id:args.args.id,text:'原文',revision:1,choices:[]}
          if(args.op==='points.list') return {library,version:1,points:atlas?.points ?? [point],redirects:{},detached:[]}
          if(args.op==='points.read') return {library,...binding}
          if(args.op==='points.excerpt') return {library,id:'n',...binding,text:'原文'}
        }
        throw new Error('Unexpected desktop operation: '+cmd+' '+args?.op)
      },
    }
  },{extraPage,atlas:atlas?atlasSample():null})
  await p.goto('https://desktop.invalid/index.html')
  const click=name=>p.getByRole('button',{name,exact:true}).click()
  return {p,click}
}
