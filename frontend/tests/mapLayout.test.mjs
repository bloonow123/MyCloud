import test from 'node:test'
import assert from 'node:assert/strict'
import { layoutPoints } from '../src/mapLayout.ts'

// Test paths use their segments as unique page IDs, not as persisted IDs.
const tree = {path:note=>note==='deleted' ? [] : note.split('/').map(id=>({id,title:id}))}
const point = (id,home,fields={})=>({id,name:id,home,bindings:[],references:[],...fields})
const position = (layout,id)=>{
  const {x,y}=layout.dots.get(id)
  return [x,y]
}

function checkBoxes(areas) {
  for (const [i,a] of areas.entries()) {
    assert.ok(a.left<a.x && a.x<a.right && a.top<a.y && a.y<a.bottom)
    for (const b of areas.slice(0,i)) {
      assert.ok(a.right<b.left || b.right<a.left || a.bottom<b.top || b.bottom<a.top,
                'overlap between '+a.id+' and '+b.id)
    }
  }
}

function verify(layout, count) {
  const {dots,regions,groups}=layout
  assert.equal(dots.size,count)
  checkBoxes(regions)
  checkBoxes(groups)
  const slots=new Set()
  const byRoot=new Map(regions.map(r=>[r.id,r]))
  for (const g of groups) {
    const parent=byRoot.get(g.region)
    assert.ok(parent.left<g.left && parent.right>g.right && parent.top<g.top && parent.bottom>g.bottom)
    for (const id of g.members) {
      const p=dots.get(id)
      assert.equal(p.group,g.id)
      assert.equal(p.region,parent.id)
      assert.ok(g.left<p.x && p.x<g.right && g.top<p.y && p.y<g.bottom)
      slots.add(p.x+','+p.y)
    }
  }
  assert.equal(slots.size,count)
  for (const r of regions) {
    for (const id of r.members) assert.equal(dots.get(id).region,r.id)
  }
}

test('map layout: one home, fall back to the first valid binding or an unassigned area',()=>{
  verify(layoutPoints([],tree),0)
  const bindings=[{note:'ignored',state:'deleted'},{note:'science/math/algebra',state:'ok'}]
  const points=[
    point('automatic',null,{bindings}),point('assigned','arts/design',{bindings}),
    point('root','science'),point('unknown',null),point('lost','deleted',{bindings}),
  ]
  const graph=layoutPoints(points,tree)
  verify(graph,points.length)
  assert.equal(graph.dots.get('automatic').group,'math')
  assert.equal(graph.dots.get('automatic').region,'science')
  assert.equal(graph.dots.get('assigned').group,'design')
  assert.equal(graph.dots.get('root').region,'science')
  assert.notEqual(graph.dots.get('root').group,'math')
  assert.equal(graph.dots.get('unknown').region,graph.dots.get('lost').region)
  assert.equal(graph.regions.length,3)
  const single=layoutPoints([points[0]],tree)
  assert.deepEqual(position(single,'automatic'),[single.regions[0].x,single.regions[0].y])
})

test('map layout: reserve old positions and choose a local slot next to an explicit neighbour',()=>{
  const peers=['a','b','c','d','e','f','g'].map(id=>point(id,'science'))
  const first=layoutPoints(peers,tree)
  const next=layoutPoints([...peers,point('h','science',{references:[{target:'e'}]})],tree,first)
  verify(next,8)
  const [ex,ey]=position(next,'e')
  const [hx,hy]=position(next,'h')
  assert.ok(Math.hypot(ex-hx,ey-hy)<=184)
  for (const p of peers) assert.deepEqual(position(next,p.id),position(first,p.id))
})

for (const size of [500,5000]) {
  test('map layout: '+size+' points retain coordinates through edits, reordering and ten additions',()=>{
    const points=Array.from({length:size+10},(_,i)=>point(String(i),'root'+(i%6)+'/group'+(i%54),{
      references:[{target:String(i-54)},{target:String(i-1)}],
    }))
    const first=layoutPoints(points.slice(0,size),tree)
    const updated=layoutPoints(points.toReversed().map(p=>({...p,lit:true,references:[]})),tree,first)
    verify(updated,size+10)
    assert.equal(updated.regions.length,6)
    assert.equal(updated.groups.length,54)
    for (const [id,old] of first.dots) {
      assert.deepEqual(position(updated,id),[old.x,old.y])
      assert.equal(updated.dots.get(id).point.lit,true)
      assert.equal(old.point.lit,undefined)
    }
  })
}

test('map layout: expansion and regrouping cannot overlap or move an unaffected region',()=>{
  const original=[point('a','math/vector'),point('b','science/lab'),point('c','math/number')]
  const first=layoutPoints(original,tree)
  const extra=Array.from({length:750},(_,i)=>point('item'+i,'math/vector'))
  const expanded=layoutPoints([...original,...extra],tree,first)
  verify(expanded,753)
  assert.deepEqual(position(first,'b'),position(expanded,'b'))
  const revised=layoutPoints([...original.slice(1),point('a','arts/vector'),point('item4','arts/vector')],tree,expanded)
  verify(revised,4)
  assert.deepEqual(position(first,'b'),position(revised,'b'))
})

test('map layout: repeated growth reuses vacated space instead of stretching the map indefinitely',()=>{
  const points=[]
  let layout
  for (let i=0;i<500;i++) {
    points.push(point(String(i),'root'+(i%6)+'/group'+(i%54)))
    layout=layoutPoints(points,tree,layout)
  }
  verify(layout,points.length)
  const footprint=graph=>Math.max(...graph.regions.map(r=>r.right))*Math.max(...graph.regions.map(r=>r.bottom))
  // A loose fragmentation bound, not a browser timing or exact-coordinate test.
  assert.ok(footprint(layout)<4*footprint(layoutPoints(points,tree)))
})
