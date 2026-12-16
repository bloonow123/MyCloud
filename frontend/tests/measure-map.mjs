// Standalone rendering benchmark, not an assertion about WebView2 or the Rust core.
import test from 'node:test'
import assert from 'node:assert/strict'
import { workspace } from './desktop-browser.mjs'

function stats(samples) {
  assert.ok(samples.length)
  samples.sort((a,b)=>a-b)
  const get=q=>Number(samples[Math.ceil(samples.length*q)-1].toFixed(2))
  return {n:samples.length, median:get(.5), p95:get(.95), max:get(1)}
}

test('5,000-point desktop sample: zoom and pan',async t=>{
  const {p,click}=await workspace(t,{sample:true})
  await p.setViewportSize({width:1210,height:806})
  await p.emulateMedia({reducedMotion:'no-preference'})
  await click('用三篇示例创建新库')
  await click('示例云图')
  const canvas=p.locator('canvas[data-count="5000"]')
  await canvas.waitFor()
  const wheel=await canvas.evaluate(async el=>{
    const box=el.getBoundingClientRect()
    const clientX=box.x+box.width/2, clientY=box.y+box.height/2
    const frame=()=>new Promise(resolve=>requestAnimationFrame(()=>resolve(performance.now())))
    const times=[]
    let last=await frame()
    for(let i=0;i<150;i++){
      const deltaY=Math.floor(i/38)%2 ? 90 : -90
      el.dispatchEvent(new WheelEvent('wheel',{clientX,clientY,deltaY,bubbles:true,cancelable:true}))
      const next=await frame()
      times.push(next-last)
      last=next
    }
    return times
  })
  await click('适应画布')
  await p.locator('canvas[data-level="region"]:not([data-transitioning])').waitFor()
  await click('知识')
  await p.locator('canvas[data-level="point"]:not([data-transitioning])').waitFor()
  const b=await canvas.boundingBox()
  await p.mouse.move(b.x+b.width/2,b.y+b.height/2)
  await p.mouse.down()
  const draw=await canvas.evaluate(async el=>{
    const b=el.getBoundingClientRect(), ctx=el.getContext('2d')
    const times=[], {setTransform,resetTransform}=ctx
    let start
    ctx.setTransform=function(...args){start=performance.now();setTransform.apply(this,args)}
    ctx.resetTransform=function(...args){resetTransform.apply(this,args);times.push(performance.now()-start)}
    try {
      for (let i=0;i<130;i++) {
        const clientX=b.x+b.width/2+Math.sin(i*.09)*160, clientY=b.y+b.height/2+Math.cos(i*.12)*100
        el.dispatchEvent(new PointerEvent('pointermove',{pointerId:1,buttons:1,bubbles:true,clientX,clientY}))
        await new Promise(requestAnimationFrame)
      }
    } finally {
      ctx.setTransform=setTransform
      ctx.resetTransform=resetTransform
    }
    return times.slice(5)
  })
  await p.mouse.up()
  console.log({canvas:[b.width,b.height], wheelFrameMs:stats(wheel), panDrawingMs:stats(draw)})
})
