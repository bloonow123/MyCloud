import test from 'node:test'
import assert from 'node:assert/strict'
import { workspace } from './desktop-browser.mjs'

const button=(p,name)=>p.getByRole('button',{name,exact:true})
const mapSettled=(p,level)=>p.locator(`canvas[data-level="${level}"]:not([data-transitioning])`).waitFor()

async function openMap(t,animated=false) {
  const {p,click}=await workspace(t,{sample:true})
  await p.setViewportSize({width:1210,height:806})
  if (animated) {
    await p.emulateMedia({reducedMotion:'no-preference'})
    await p.clock.install()
  }
  await click('用三篇示例创建新库')
  await click('示例云图')
  const canvas=p.locator('canvas[data-count="5000"]')
  await canvas.waitFor()
  return {p,click,canvas}
}

test('map: a new layer, a reversed wheel and a drag interrupt zoom without replaying the old target',async t=>{
  const {p,click,canvas}=await openMap(t,true)
  await click('知识')
  await mapSettled(p,'point')
  const zoom=async()=>parseInt(await p.locator('.zoom span').innerText())
  const box=await canvas.boundingBox()
  const clientX=box.x+box.width/2, clientY=box.y+box.height/2
  await p.mouse.move(clientX,clientY)

  // Step the page clock, not wall time, so each interruption lands mid-flight.
  await p.clock.pauseAt(Date.now()+1000)
  const start=await zoom()
  await button(p,'原文').dispatchEvent('click')
  await p.clock.runFor(48)
  assert.equal(await canvas.getAttribute('data-transitioning'),'true')
  assert.ok(await zoom()>start)
  await button(p,'领域').dispatchEvent('click')
  await p.clock.runFor(1000)
  assert.equal(await canvas.getAttribute('data-level'),'region')
  assert.equal(await canvas.getAttribute('data-transitioning'),null)
  assert.ok(await zoom()<start)

  await button(p,'知识').dispatchEvent('click')
  await p.clock.runFor(1000)
  const before=await zoom()
  await canvas.dispatchEvent('wheel',{clientX,clientY,deltaY:-120})
  await p.clock.runFor(32)
  const rising=await zoom()
  assert.ok(rising>before)
  assert.equal(await canvas.getAttribute('data-transitioning'),'true')
  await canvas.dispatchEvent('wheel',{clientX,clientY,deltaY:120})
  await p.clock.runFor(48)
  assert.ok(await zoom()<rising)

  await button(p,'原文').dispatchEvent('click')
  await p.clock.runFor(48)
  const interrupted=await zoom()
  assert.equal(await canvas.getAttribute('data-transitioning'),'true')
  await p.mouse.down()
  await p.mouse.move(clientX+50,clientY+30)
  await p.mouse.up()
  await p.clock.runFor(1000)
  assert.equal(await canvas.getAttribute('data-transitioning'),null)
  assert.equal(await zoom(),interrupted)
})

async function recordCurves(canvas) {
  // Record the actual citation curves per frame, independent of palette and layout.
  await canvas.evaluate(el=>{
    const ctx=el.getContext('2d')
    const {clearRect,quadraticCurveTo,fillText}=ctx
    ctx.clearRect=(...args)=>{el.curves={};el.labels={};clearRect.apply(ctx,args)}
    ctx.fillText=(name,x,y,...args)=>{
      el.labels[name]={x,y}
      fillText.call(ctx,name,x,y,...args)
    }
    ctx.quadraticCurveTo=(...args)=>{
      el.curves[args.join(',')]=ctx.strokeStyle
      quadraticCurveTo.apply(ctx,args)
    }
  })
}

async function checkHover(canvas,position) {
  const before=await canvas.evaluate(el=>el.curves)
  await canvas.hover({position})
  const after=await canvas.evaluate(el=>new Promise(resolve=>requestAnimationFrame(()=>resolve(el.curves))))
  const keys=Object.keys(before)
  assert.ok(keys.every(k=>k in after))
  assert.ok(keys.some(k=>before[k]!==after[k]))
  assert.ok(keys.some(k=>before[k]===after[k]))
}

test('map: hovering a point highlights its citations without removing the other visible curves',async t=>{
  const {p,canvas}=await openMap(t)
  const levels=p.getByRole('group',{name:'云图层级'})
  assert.deepEqual(await levels.getByRole('button').allTextContents(),['领域','方向','知识','原文'])
  await button(p,'领域').click()
  await mapSettled(p,'region')
  await recordCurves(canvas)
  await button(p,'知识').click()
  await mapSettled(p,'point')
  const box=await canvas.boundingBox()
  await checkHover(canvas,{x:box.width/2,y:(box.height-44)/2})
})

test('map: hovering a direct point at the direction layer keeps the unrelated citation visible',async t=>{
  const {p,click}=await workspace(t)
  await p.setViewportSize({width:1480,height:910})
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    const points=['A','B','C','D'].map(id=>({
      id,name:id,description:'',visits:null,binding:{note:'a',kind:'page',anchor:null,state:'ok',start:0,end:1,revision:1,title:'甲'},
      references:id==='A' || id==='C' ? [{target:id==='A'?'B':'D',line:0,embed:false}] : [],
    }))
    ipc.invoke=async(cmd,args)=>cmd==='knowledge' && args.op==='points.list'
      ? {library:'test',version:1,points,redirects:{},detached:[]} : invoke(cmd,args)
  })
  await click('新建知识库')
  await click('知识云图')
  const canvas=p.locator('canvas[data-count="4"]')
  await canvas.waitFor()
  await click('领域')
  await mapSettled(p,'region')
  await recordCurves(canvas)
  await click('方向')
  await mapSettled(p,'group')
  assert.equal(await canvas.evaluate(el=>Object.keys(el.curves).length),2)
  await checkHover(canvas,await canvas.evaluate(el=>el.labels.A))
})

test('map: reduced motion draws the requested layer on the next frame',async t=>{
  const {p,click}=await openMap(t)
  await click('知识')
  await mapSettled(p,'point')
  for (const [name,level] of [['领域','region'],['原文','excerpt']]) {
    const state=await button(p,name).evaluate(async control=>{
      control.click()
      await new Promise(requestAnimationFrame)
      return {...document.querySelector('canvas[data-level]').dataset}
    })
    assert.equal(state.level,level)
    assert.equal(state.transitioning,undefined)
  }
})
