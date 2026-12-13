// Standalone; run after a build with node --test frontend/tests/measure-map.mjs.
// Each size/latency pair owns a fresh temporary library and browser context.
import test from 'node:test'
import assert from 'node:assert/strict'
import {isDeepStrictEqual} from 'node:util'
import {button, setup} from './browser.mjs'

const words=['Linux','监听端口','ss','栈']
const map='canvas[aria-label="知识点引用图"]'
const round=value=>Math.round(value*10)/10

function summarize(samples) {
  assert.ok(samples.length)
  const sorted=[...samples].sort((a,b)=>a-b)
  const mid=Math.floor(sorted.length/2)
  return {n:samples.length,median:round((sorted[mid]+sorted[sorted.length-1-mid])/2),
    max:round(sorted.at(-1)),slowest:samples.indexOf(sorted.at(-1))+1}
}

// Start on an actual control event, not before Playwright waits for it to
// become actionable. End one animation frame after the matching canvas draw.
async function measure(p, control, event, action, selector) {
  if (control) await control.evaluate((el,name)=>{
    el.addEventListener(name,()=>performance.mark('inputStart'),{once:true,capture:true})
  },event)
  await action()
  return p.evaluate(selector=>new Promise((resolve,reject)=>{
    const start=performance.getEntriesByName('inputStart').at(-1)?.startTime ?? 0
    function check() {
      if (document.querySelector(selector)) requestAnimationFrame(()=>resolve(performance.now()-start))
      else if (performance.now()-start>15_000) reject(new Error('No draw: '+selector))
      else requestAnimationFrame(check)
    }
    check()
  }),selector)
}

async function drag(p) {
  const canvas=p.locator(map)
  const box=await canvas.boundingBox()
  await p.mouse.move(box.x+box.width*0.25,box.y+box.height*0.4)
  await p.mouse.down()
  await p.evaluate(()=>{
    const frames=window.dragFrames=[]
    function tick(now) {
      frames.push(now)
      window.nextDragFrame=requestAnimationFrame(tick)
    }
    window.nextDragFrame=requestAnimationFrame(tick)
  })
  await p.mouse.move(box.x+box.width*0.65,box.y+box.height*0.6,{steps:60})
  const frames=await p.evaluate(()=>{
    cancelAnimationFrame(window.nextDragFrame)
    return window.dragFrames
  })
  await p.mouse.up()
  return summarize(frames.slice(1).map((end,i)=>end-frames[i]))
}

async function appendAndRebuild(p, before, count) {
  // The writes and the index rebuild are real authenticated HTTP requests;
  // no SQL or test-specific routes are involved once the service starts.
  const rebuild=await p.evaluate(async ({library,version,target})=>{
    const {csrf}=await (await fetch('/api/session')).json()
    async function post(url,body) {
      const res=await fetch(url,{method:'POST',body:JSON.stringify(body),
        headers:{'Content-Type':'application/json','X-CSRF-Token':csrf}})
      const data=await res.json()
      if (!res.ok) throw new Error(data.error)
      return data
    }
    for (let i=0;i<10;i++) {
      const change=await post('/api/points',{
        action:'put',id:crypto.randomUUID(),requestId:crypto.randomUUID(),library,base:version,
        name:'追加问题 '+i,question:'新增引用',aliases:[],lit:false,bindings:[],
        references:[{target,context:'追加到已有概念'}],
      })
      if (change.version!==++version) throw new Error('Unexpected point version')
    }
    const start=performance.now()
    const result=await post('/api/search/rebuild',{library})
    return {...result,ms:performance.now()-start}
  },{library:before.library,version:before.version,target:before.points[1].id})
  assert.equal(rebuild.partial,false)
  const refresh=button(p,'刷新云图')
  const refreshMs=await measure(p,refresh,'click',()=>refresh.click(),map+'[data-count="'+(count+10)+'"]')
  const after=await snapshot(p)
  assert.equal(after.version,before.version+10)
  assert.equal(after.points.length,count+10)
  assert.ok(isDeepStrictEqual(after.points.slice(0,count),before.points),'Existing points changed')
  return {pages:rebuild.count,rebuildMs:round(rebuild.ms),afterAppendRefreshMs:round(refreshMs)}
}

async function snapshot(p) {
  const response=await p.request.get(new URL('/api/points',p.url()).href)
  assert.equal(response.status(),200)
  return response.json()
}

for (const count of [500,5000]) for (const latency of [0,100]) {
  test('knowledge map: '+count+' points; '+latency+' ms network latency', async t=>{
    const {p}=await setup(t,'scratch',{initializer:['-m','backend.tests.map_sample',String(count)]})
    await p.setViewportSize({width:1360,height:876})
    if (latency) {
      const cdp=await p.context().newCDPSession(p)
      await cdp.send('Network.enable')
      await cdp.send('Network.emulateNetworkConditions',{
        offline:false,latency,downloadThroughput:-1,uploadThroughput:-1,
      })
    }
    const ready=map+'[data-count="'+count+'"][data-level]'
    const enter=button(p,'知识云图')
    const firstMs=await measure(p,enter,'click',()=>enter.click(),ready)
    const reloadMs=await measure(p,null,null,()=>p.reload(),ready)
    const before=await snapshot(p)
    assert.equal(before.points.length,count)
    const links=before.points.reduce((n,point)=>n+point.references.length,0)
    const level=await p.locator(map).getAttribute('data-level')
    const dragMs=await drag(p)
    const search=p.getByLabel('查找知识点',{exact:true})
    const matches=words.map(word=>before.points.filter(point=>
      [point.name,point.question,...point.aliases].some(text=>text.toLowerCase().includes(word.toLowerCase()))).length)
    const query=[]
    for (let i=0;i<16;i++) {
      const index=i%words.length
      assert.ok(matches[index]>0)
      query.push(await measure(p,search,'input',()=>search.fill(words[index]),
        ready+'[data-matches="'+matches[index]+'"]'))
    }
    await search.fill('')
    const api=await p.evaluate(async terms=>{
      const out=[]
      for (const term of terms) {
        const start=performance.now()
        const res=await fetch('/api/search?q='+encodeURIComponent(term))
        const data=await res.json()
        if (!res.ok || !data.results.length) throw new Error('No search hit: '+term)
        out.push({ms:performance.now()-start,points:data.points.length,id:data.results[0].id})
      }
      return out
    },[...words,'散页核对词'])
    const unbound=api.pop()
    assert.equal(unbound.id,'scratch')
    assert.equal(unbound.points,0)
    assert.ok(api.every(hit=>hit.points>0))
    const check=await appendAndRebuild(p,before,count)
    console.log(JSON.stringify({count,links,latency,level,firstMs:round(firstMs),reloadMs:round(reloadMs),
      dragMs,filterMs:summarize(query),searchMs:api.map(hit=>round(hit.ms)),...check}))
  })
}
