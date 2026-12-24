import test from 'node:test'
import assert from 'node:assert/strict'
import { workspace } from './desktop-browser.mjs'

const button=(p,name)=>p.getByRole('button',{name,exact:true})
const mapSettled=(p,level)=>p.locator(`canvas[data-level="${level}"]:not([data-transitioning])`).waitFor()

async function openMap(t,animated=false) {
  const {p,click}=await workspace(t,{atlas:true})
  await p.setViewportSize({width:1210,height:806})
  if (animated) {
    await p.emulateMedia({reducedMotion:'no-preference'})
    await p.clock.install()
  }
  await click('打开知识库')
  await click('知识云图')
  const canvas=p.locator('canvas[data-count="5000"]')
  await canvas.waitFor()
  return {p,click,canvas}
}

test('map: a new layer, a reversed wheel and a drag interrupt zoom without replaying the old target',async t=>{
  const {p,click,canvas}=await openMap(t,true)
  await click('方向')
  await mapSettled(p,'group')
  const zoom=async()=>parseInt(await p.locator('.zoom span').innerText())
  const box=await canvas.boundingBox()
  const clientX=box.x+box.width/2, clientY=box.y+box.height/2
  await p.mouse.move(clientX,clientY)

  // Step the page clock, not wall time, so each interruption lands mid-flight.
  await p.clock.pauseAt(Date.now()+1000)
  const start=await zoom()
  await button(p,'知识').dispatchEvent('click')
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

  await button(p,'方向').dispatchEvent('click')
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

async function checkHover(canvas,position,selectionOnly=false) {
  const before=await canvas.evaluate(el=>el.curves)
  await canvas.hover({position})
  const after=await canvas.evaluate(el=>new Promise(resolve=>requestAnimationFrame(()=>resolve(el.curves))))
  const keys=Object.keys(before)
  assert.ok(keys.every(k=>k in after))
  assert.ok(keys.some(k=>before[k]!==after[k]))
  if (selectionOnly) assert.ok(Object.keys(after).length>keys.length)
  else assert.ok(keys.some(k=>before[k]===after[k]))
}

test('map: hovering a point highlights its citations without removing the other visible curves',async t=>{
  const {p,canvas}=await openMap(t)
  const levels=p.getByRole('group',{name:'云图层级'})
  assert.deepEqual(await levels.getByRole('button').allTextContents(),['领域','方向','知识'])
  await button(p,'领域').click()
  await mapSettled(p,'region')
  await recordCurves(canvas)
  await button(p,'知识').click()
  await mapSettled(p,'point')
  const box=await canvas.boundingBox()
  await checkHover(canvas,{x:box.width/2,y:(box.height-44)/2})
})

test('map: hovering a second point preserves offscreen and density-filtered citations',async t=>{
  const {p,click,canvas}=await openMap(t)
  await p.setViewportSize({width:2660,height:1560})
  await recordCurves(canvas)
  await click('查看知识点：线性张成 · 4')
  await mapSettled(p,'point')
  const {labels,curves,width,height}=await canvas.evaluate(el=>({
    labels:el.labels,curves:Object.keys(el.curves),width:el.clientWidth,height:el.clientHeight,
  }))
  // In the dense view only point 4's three links should show, including a distant island.
  const points=Object.entries(labels).filter(([name])=>name.includes(' · '))
  assert.ok(points.length>120)
  assert.equal(curves.length,3)
  assert.ok(curves.some(key=>{
    const [,,x,y]=key.split(',').map(Number)
    return x < -130 || x > width+130 || y < -94 || y > height+94
  }))
  const [,{x,y}]=points.find(([name,{x,y}])=>!name.endsWith(' · 4') &&
    x>50 && x<width-50 && y>65 && y<height-65)
  await checkHover(canvas,{x,y:y-20},true)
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
  await click('打开知识库')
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
  for (const [name,level] of [['领域','region'],['知识','point']]) {
    const state=await button(p,name).evaluate(async control=>{
      control.click()
      await new Promise(requestAnimationFrame)
      return {...document.querySelector('canvas[data-level]').dataset}
    })
    assert.equal(state.level,level)
    assert.equal(state.transitioning,undefined)
  }
})

async function smallMap(t,reverse=false) {
  const {p,click}=await workspace(t)
  await p.setViewportSize({width:1920,height:1080})
  await p.evaluate(reverse=>{
    const ipc=window.__TAURI_INTERNALS__, invoke=ipc.invoke
    const points=['黎曼猜想','数学分析·致谢'].map((name,i)=>({
      id:'k'+i,name,description:'',visits:null,
      binding:{note:i?'b':'a',kind:'page',anchor:null,revision:1,start:0,end:3,state:'ok'},
      references:i===(reverse?0:1)?[{target:'k'+(1-i),line:2,embed:false}]:[],
    }))
    ipc.invoke=async(cmd,args)=>{
      const result=await invoke(cmd,args)
      if(cmd==='select_library') {
        result.pages[0].title='数学'
        result.pages[1].title='数学分析'
      }
      if(cmd==='knowledge' && args.op==='points.list') result.points=points
      return result
    }
  },reverse)
  await click('打开知识库')
  await click('知识云图')
  const canvas=p.locator('canvas[data-count="2"]')
  await canvas.waitFor()
  return {p,click,canvas}
}

test('map: a small library returns to its region when zooming out to the overview',async t=>{
  const {p,click,canvas}=await smallMap(t)
  const percent=async()=>parseInt(await p.locator('.zoom span').innerText())
  await click('领域')
  await mapSettled(p,'region')
  const initial=await percent()
  assert.equal(initial,115)
  const box=await canvas.boundingBox()
  const clientX=box.x+box.width/2,clientY=box.y+box.height/2
  for (const [deltaY,level] of [[-150,'group'],[-150,'point'],[150,'group'],[150,'region']]) {
    await canvas.dispatchEvent('wheel',{clientX,clientY,deltaY})
    await mapSettled(p,level)
  }
  assert.equal(await percent(),initial)
  for (let i=0;i<3;i++) await canvas.dispatchEvent('wheel',{clientX,clientY,deltaY:170})
  await p.waitForFunction(()=>parseInt(document.querySelector('.zoom span').textContent)<=55)
  assert.equal(await canvas.getAttribute('data-level'),'region')

  await click('适应画布')
  await mapSettled(p,'region')
  assert.equal(await percent(),initial)
  for (const [control,level] of [['放大云图','group'],['放大云图','point'],['缩小云图','group'],['缩小云图','region']]) {
    await click(control)
    await mapSettled(p,level)
  }
  assert.equal(await percent(),initial)
  await click('方向')
  await mapSettled(p,'group')
  const middle=await percent()
  await click('知识')
  await mapSettled(p,'point')
  assert.ok(initial<middle && middle<await percent())
  await click('缩小云图')
  await mapSettled(p,'group')
})

// One subdomain and one point directly on its parent have different shapes.
// Read the geometry the canvas actually draws, not the layout's world coordinates.
for (const reverse of [false,true]) {
  test('map: direction links connect '+(reverse?'parent point → subdomain':'subdomain → parent point'),async t=>{
    const {p,click,canvas}=await smallMap(t,reverse)
    await canvas.evaluate(el=>{
      const ctx=el.getContext('2d')
      let start
      for(const [method,record] of Object.entries({
        clearRect(){el.frame={}},
        moveTo(x,y){
          const pos=ctx.getTransform().transformPoint({x,y})
          start={x:pos.x,y:pos.y}
        },
        quadraticCurveTo(cx,cy,x,y){el.frame.curve=[start,{x,y}]},
        lineTo(){el.frame.tip=start},
        arc(x,y,r){el.frame.point={x,y,r}},
        fillText(text,x,y){
          if(text==='数学分析') el.frame.island={x,y,halfWidth:ctx.measureText(text).width/2}
          if(text==='1') el.frame.badge={x,y}
        },
      })) {
        const draw=ctx[method].bind(ctx)
        ctx[method]=(...args)=>{record(...args);draw(...args)}
      }
    })
    await click('方向')
    await p.locator('canvas[data-level="group"]:not([data-transitioning])').waitFor()
    const {curve,point,island,tip,badge}=await canvas.evaluate(el=>el.frame)
    const [shore,dot]=reverse?curve.reverse():curve
    const distance=pos=>Math.hypot(pos.x-point.x,pos.y-point.y)
    assert.ok(distance(dot)<=point.r+4,`curve ends ${distance(dot)} px from a point of radius ${point.r}`)
    assert.ok(Math.abs(shore.x-island.x)<=island.halfWidth+9 && Math.abs(shore.y-island.y)<18,
      'curve must reach the visible subdomain name')
    if(!reverse) assert.ok(Math.abs(distance(tip)-point.r)<5,'arrow tip must reach the point rim')
    assert.ok(badge,'the citation count must stay visible')
    await canvas.click({position:badge})
    const trace=p.getByRole('dialog',{name:'引用清单'})
    await trace.waitFor()
    const names=['数学分析·致谢','黎曼猜想']
    assert.deepEqual(await trace.locator('.relation button').allTextContents(),reverse?names.reverse():names)
  })
}
