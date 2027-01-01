import test from 'node:test'
import assert from 'node:assert/strict'
import { workspace } from './map-browser.mjs'

const button=(p,name)=>p.getByRole('button',{name,exact:true})
const mapSettled=(p,level)=>p.locator(`canvas[data-level="${level}"]:not([data-transitioning])`).waitFor()

function openMap(t,animated=false) {
  return workspace(t,{animated})
}
function point(path,name,references=[]){
  return {path,name,line:1,endLine:6,references,version:'v1'}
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
  const path='数学/甲.md'
  const points=['A','B','C','D'].map((name,i)=>point(path,name,i%2===0?[{path,name:i?'D':'B',line:2}]:[]))
  const {p,click,canvas}=await workspace(t,{points,width:1480,height:910})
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

function smallMap(t,reverse=false) {
  const points=[point('数学/猜想.md','黎曼猜想'),point('数学/数学分析/谢辞.md','数学分析·致谢')]
  const {path,name}=points[reverse?1:0]
  points[reverse?0:1].references.push({path,name,line:3})
  return workspace(t,{points,width:1920,height:1080})
}

test('map: fitting a large layout always means 100%, including after a resize',async t=>{
  const {p,click,canvas}=await openMap(t)
  const percentage=()=>p.locator('.zoom span').innerText()
  await click('适应画布')
  await mapSettled(p,'region')
  assert.equal(await percentage(),'100%')
  await click('放大云图')
  await p.locator('canvas:not([data-transitioning])').waitFor()
  assert.equal(await percentage(),'125%')
  const before=await canvas.boundingBox()
  await p.setViewportSize({width:920,height:560})
  await p.waitForFunction(w=>document.querySelector('canvas').clientWidth!==w,before.width)
  await click('适应画布')
  await mapSettled(p,'region')
  assert.equal(await percentage(),'100%')
})

test('map: a small library returns to its region when zooming out to the overview',async t=>{
  const {p,click,canvas}=await smallMap(t)
  const percent=async()=>parseInt(await p.locator('.zoom span').innerText())
  await click('领域')
  await mapSettled(p,'region')
  const initial=await percent()
  assert.equal(initial,100)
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

test('map: address-specific excerpt, repeated citation lines and versioned navigation',async t=>{
  const a=point('数学/甲.md','误差')
  const b=point('计算机/乙.md','误差')
  a.references=[2,4].map(line=>({path:b.path,name:b.name,line}))
  const {p,click}=await workspace(t,{points:[a,b]})
  await p.getByRole('button',{name:'查看知识点：误差'}).first().click()
  await mapSettled(p,'point')
  await p.getByText('摘录：误差',{exact:true}).waitFor()
  await click('打开原文')
  assert.deepEqual(await p.evaluate(()=>window.locationRead),{path:a.path,line:1,version:'v1'})
  await click('领域')
  await mapSettled(p,'region')
  await click('引用清单')
  const trace=p.getByRole('dialog',{name:'引用清单'})
  assert.equal(await trace.locator('article').count(),2)
  await click('打开出处：数学/甲.md · 第 4 行')
  assert.deepEqual(await p.evaluate(()=>window.locationRead),{path:a.path,line:4,version:'v1'})
  assert.equal(await button(p,'全文搜索').count(),0)
  assert.equal(await button(p,'快速打开').count(),0)
})

test('map: content-only edits and link changes preserve viewport, latest citation opens its own line',async t=>{
  const {p,click,canvas}=await smallMap(t)
  await click('查看知识点：数学分析·致谢')
  await mapSettled(p,'point')
  await recordCurves(canvas)
  await click('放大云图')
  const drawnLabels=()=>canvas.evaluate(el=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve(el.labels)))))
  const before=await drawnLabels()
  assert.ok(before['数学分析·致谢'])
  const zoom=await p.locator('.zoom span').innerText()
  await p.evaluate(()=>{
    const [a,b]=window.mapState.points
    window.mapState.points=[a,{...b,endLine:9}]
  })
  await p.getByText('数学/数学分析/谢辞.md · 第 1–9 行').waitFor()
  assert.deepEqual(await drawnLabels(),before)
  await p.evaluate(()=>{
    const [a,b]=window.mapState.points
    window.mapState.points=[a,{...b,references:[{...b.references[0],line:5}]}]
  })
  await click('引用清单')
  await click('打开出处：数学/数学分析/谢辞.md · 第 5 行')
  assert.deepEqual(await p.evaluate(()=>window.locationRead),{path:'数学/数学分析/谢辞.md',line:5,version:'v1'})
  await p.evaluate(()=>{
    const [a,b]=window.mapState.points
    window.mapState.points=[a,{...b,references:[]}]
  })
  await button(p,'引用清单').waitFor({state:'detached'})
  await click('返回文章')
  await p.evaluate(()=>{ window.mapState.visible=true })
  await mapSettled(p,'point')
  assert.equal(await p.locator('.zoom span').innerText(),zoom)
})

test('map: a standalone grey TODO is created, renamed and removed without creating a document',async t=>{
  const {p,click}=await workspace(t,{points:[]})
  const field=p.getByRole('textbox',{name:'待办名称'})
  await click('新建灰点')
  await field.fill('矩阵分解')
  await click('保存灰点')
  await p.locator('canvas[data-count="1"]').waitFor()
  assert.equal(await p.locator('.details h2').innerText(),'矩阵分解')
  assert.equal(await button(p,'打开原文').count(),0)
  await click('编辑灰点')
  await field.fill('矩阵范数')
  await click('保存灰点')
  await p.getByRole('heading',{name:'矩阵范数'}).waitFor()
  assert.deepEqual(await p.evaluate(()=>window.todoDisk.items),['矩阵范数'])
  await click('完成待办')
  await click('确认移除')
  await p.locator('canvas[data-count="0"]').waitFor()
  assert.deepEqual(await p.evaluate(()=>window.todoDisk.items),[])
  assert.equal(await p.evaluate(()=>window.commits),3)
})

test('map: a concurrent TODO edit never overwrites the other writer or discards typed input',async t=>{
  const {p,click}=await workspace(t,{points:[],todos:['待整理']})
  await click('查看灰点：待整理')
  await click('编辑灰点')
  const field=p.getByRole('textbox',{name:'待办名称'})
  await field.fill('自己的输入')
  await p.evaluate(()=>{window.todoDisk.version='v2';window.todoDisk.items=['外部改动']})
  await click('保存灰点')
  await p.getByText(/待办文件已变化/).waitFor()
  assert.equal(await field.inputValue(),'自己的输入')
  await click('取消')
  await click('查看灰点：外部改动')
  assert.equal(await p.evaluate(()=>window.commits),0)
})

test('map: root notes are lit, stale preview responses are ignored, grey points remain separate',async t=>{
  const {p,click}=await workspace(t,{points:[point('根.md','入门'),point('另.md','第二点')],todos:['入门']})
  await p.evaluate(()=>{
    const ipc=window.__TAURI_INTERNALS__, previous=ipc.invoke
    ipc.invoke=async (cmd,args)=>{
      const result=await previous(cmd,args)
      if (cmd==='locate' && args.path==='根.md') await new Promise(resolve=>{window.resumeRead=resolve})
      return result
    }
  })
  await click('查看知识点：入门')
  await p.waitForFunction(()=>!!window.resumeRead)
  await click('查看知识点：第二点')
  await p.getByText('摘录：第二点').waitFor()
  await p.evaluate(()=>window.resumeRead())
  await click('打开原文')
  assert.deepEqual(await p.evaluate(()=>window.locationRead),{path:'另.md',line:1,version:'v1'})
  assert.equal(await p.locator('.snippet p').innerText(),'摘录：第二点')
  await click('查看灰点：入门')
  assert.equal(await button(p,'打开原文').count(),0)
})

test('map: a newer tree cannot lend an old point its current file version',async t=>{
  const {p,click}=await workspace(t,{points:[point('甲.md','精度')]})
  await click('查看知识点：精度')
  await p.getByText('摘录：精度').waitFor()
  await p.evaluate(()=>{
    const {library}=window.mapState
    window.mapState.library={...library,generation:2,entries:[{path:'甲.md',dir:false,version:'v2'}]}
  })
  await click('打开原文')
  assert.equal(await p.evaluate(()=>window.locationRead),undefined)
  assert.match(await p.evaluate(()=>window.warning),/无法核对/)
  await p.evaluate(()=>{
    const [point]=window.mapState.points
    window.mapState.points=[{...point,line:3,version:'v2'}]
  })
  await click('打开原文')
  assert.deepEqual(await p.evaluate(()=>window.locationRead),{path:'甲.md',line:3,version:'v2'})
})
