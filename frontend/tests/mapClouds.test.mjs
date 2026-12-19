import test from 'node:test'
import assert from 'node:assert/strict'
import { layoutPoints } from '../src/mapLayout.ts'
import { shorelines } from '../src/mapClouds.ts'

function sample(sizes) {
  const tree={path:note=>note.split('/').map(id=>({id,title:id}))}
  const points=sizes.flatMap((count,i)=>Array.from({length:count},(_,j)=>({
    id:i+'-'+j,home:'science/group'+i,bindings:[],references:[],
  })))
  return layoutPoints(points,tree)
}

function area(ring) {
  let sum=0, a=ring.at(-1)
  for (const b of ring) {
    sum+=a.x*b.y-a.y*b.x
    a=b
  }
  return Math.abs(sum)/2
}

function inside(ring,{x,y}) {
  let odd=false, a=ring.at(-1)
  for (const b of ring) {
    if ((a.y>y)!==(b.y>y) && x<a.x+(y-a.y)*(b.x-a.x)/(b.y-a.y)) odd=!odd
    a=b
  }
  return odd
}

test('clouds: a single subdomain still leaves a distinct parent shore',()=>{
  for (const size of [1,70,680]) {
    const {regions,groups}=shorelines(sample([size]))
    const ratio=area(groups[0].rim)/area(regions[0].rim)
    assert.ok(ratio>0 && ratio<=.6,'single group area ratio '+ratio)
  }
})

test('clouds: inner strokes stay inside without copying the outer shape at a fixed scale',()=>{
  const layout=sample([66,68,66])
  const result=shorelines(layout)
  assert.deepEqual(shorelines(layout),result)
  for (const {area:box,rim,inner} of [...result.regions,...result.groups]) {
    assert.ok(area(inner)>0 && inner.every(p=>inside(rim,p)),box.id)
    // A fixed x/y shrink gives the same ratio at opposite ends of each axis,
    // even when x and y use different factors or the rings are sampled differently.
    const changes=['x','y'].some(axis=>{
      const outer=rim.map(p=>p[axis]), inset=inner.map(p=>p[axis])
      return Math.abs(Math.min(...inset)/Math.min(...outer)-Math.max(...inset)/Math.max(...outer))>.001
    })
    assert.ok(changes,'uniform inset: '+box.id)
  }
})

test('clouds: each subdomain stays mostly within its parent, including small outliers',()=>{
  for (const sizes of [[66,68,66],[66,66],[1,3,21,125,8],[1000,1,1]]) {
    const {regions:[parent],groups}=shorelines(sample(sizes))
    assert.equal(groups.length,sizes.length)
    for (const {area:g,rim} of groups) {
      // Rings use the bounds centre, not the label position of a singleton.
      const x=(g.left+g.right-parent.area.left-parent.area.right)/2
      const y=(g.top+g.bottom-parent.area.top-parent.area.bottom)/2
      assert.ok(inside(parent.rim,{x,y}),g.id)
      const covered=rim.filter(p=>inside(parent.rim,{x:x+p.x,y:y+p.y})).length
      assert.ok(covered/rim.length>=.95,g.id+' covered: '+covered+'/'+rim.length)
    }
  }
})

test('clouds: mother islands enclose root-direct points and pinned empty islands produce valid shorelines',()=>{
  const pages=[
    {id:'physics',title:'物理',parent:null,position:1,revision:1,island:true},
    {id:'mechanics',title:'力学',parent:'physics',position:1,revision:1,island:true},
    {id:'emptyRoot',title:'空白领域',parent:null,position:2,revision:1,island:true},
  ]
  const byId=new Map(pages.map(p=>[p.id,p]))
  const tree={
    notes:{value:pages},
    path(id) {
      const chain=[]
      let cur=byId.get(id)
      while (cur) { chain.unshift(cur); cur=cur.parent ? byId.get(cur.parent) : undefined }
      return chain
    },
  }
  const points=[
    {id:'root1',home:'physics',bindings:[],references:[]},
    {id:'root2',home:'physics',bindings:[],references:[]},
    {id:'sub1',home:'mechanics',bindings:[],references:[]},
  ]
  const layout=layoutPoints(points,tree)
  const result=shorelines(layout)
  assert.equal(result.regions.length,2)
  assert.equal(result.groups.length,1)
  const physics=result.regions.find(r=>r.area.id==='physics')
  const empty=result.regions.find(r=>r.area.id==='emptyRoot')
  assert.ok(physics && empty)
  assert.ok(area(empty.rim)>0 && area(empty.inner)>0)
  const cx=(physics.area.left+physics.area.right)/2
  const cy=(physics.area.top+physics.area.bottom)/2
  for (const id of ['root1','root2']) {
    const dot=layout.dots.get(id)
    assert.equal(dot.group,null)
    assert.ok(inside(physics.rim,{x:dot.x-cx,y:dot.y-cy}),'root-direct dot inside parent rim: '+id)
  }
})
