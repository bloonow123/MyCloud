import test from 'node:test'
import assert from 'node:assert/strict'
import { connections } from '../src/citations.ts'
import { layoutPoints } from '../src/mapLayout.ts'

// Test paths use their segments as unique page IDs, not as persisted IDs.
const tree = {path:note=>note==='deleted' ? [] : note.split('/').map(id=>({id,title:id}))}
const point = (id,note,fields={})=>({id,name:id,binding:note?{note,state:'ok'}:null,references:[],...fields})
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
  const byGroup=new Map(groups.map(g=>[g.id,g]))
  for (const g of groups) {
    const parent=byRoot.get(g.region)
    assert.ok(parent)
    assert.ok(parent.left<g.left && parent.right>g.right && parent.top<g.top && parent.bottom>g.bottom)
    for (const id of g.members) {
      const p=dots.get(id)
      assert.equal(p.group,g.id)
      assert.equal(p.region,parent.id)
      assert.ok(Math.min(p.x-g.left,g.right-p.x,p.y-g.top,g.bottom-p.y)>=40)
      slots.add(p.x+','+p.y)
    }
  }
  for (const [id,p] of dots) {
    if (p.group!==null) {
      assert.ok(byGroup.has(p.group))
      continue
    }
    if (p.region===null) {
      for(const r of regions) assert.ok(p.x<r.left || p.x>r.right || p.y<r.top || p.y>r.bottom)
      slots.add(p.x+','+p.y)
      continue
    }
    const parent=byRoot.get(p.region)
    assert.ok(parent)
    assert.ok(parent.left<p.x && p.x<parent.right && parent.top<p.y && p.y<parent.bottom)
    for (const g of groups) {
      if (g.region!==p.region) continue
      assert.ok(p.x<g.left || p.x>g.right || p.y<g.top || p.y>g.bottom,
                'root-direct point '+id+' overlaps group '+g.id)
    }
    slots.add(p.x+','+p.y)
  }
  assert.equal(slots.size,count)
  for (const r of regions) {
    for (const id of r.members) assert.equal(dots.get(id).region,r.id)
  }
}

test('map layout: one binding determines membership, unbound and unresolved points stay outside',()=>{
  verify(layoutPoints([],tree),0)
  const points=[
    point('automatic','science/math/algebra'),point('assigned','arts/design'),
    point('root','science'),point('unknown',null),point('lost',null,{binding:{note:'science',state:'unresolved'}}),
  ]
  const graph=layoutPoints(points,tree)
  verify(graph,points.length)
  assert.equal(graph.dots.get('automatic').group,'math')
  assert.equal(graph.dots.get('automatic').region,'science')
  assert.equal(graph.dots.get('assigned').group,'design')
  assert.equal(graph.dots.get('root').region,'science')
  assert.equal(graph.dots.get('root').group,null)
  assert.deepEqual(graph.groups.map(g=>g.id).sort(),['design','math'])
  assert.equal(graph.dots.get('unknown').region,graph.dots.get('lost').region)
  assert.equal(graph.dots.get('unknown').group,null)
  assert.equal(graph.regions.length,2)
  assert.equal(graph.dots.get('unknown').region,null)
  const single=layoutPoints([points[0]],tree)
  assert.deepEqual(position(single,'automatic'),[single.regions[0].x,single.regions[0].y])
})

test('map layout: a grey point keeps its identity across references and lighting, without a ghost island',()=>{
  const grey=Array.from({length:80},(_,i)=>point('g'+i,null))
  const page=point('p','science/math',{references:[{target:'g0',line:2,embed:false}]})
  const blank=layoutPoints(grey,tree)
  assert.equal(blank.regions.length,0)
  verify(blank,80)
  const a=layoutPoints([page,...grey],tree,blank)
  verify(a,81)
  assert.equal(a.regions.length,1)
  const b=layoutPoints([page,...grey.slice(1),point('g0','arts/design')],tree,a)
  verify(b,81)
  assert.equal(connections(a,'region')[0].to,'g0')
  assert.equal(connections(b,'region')[0].to,'arts')
  assert.equal(connections(b,'point')[0].to,'g0')
  assert.deepEqual(position(a,'p'),position(b,'p'))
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

test('map layout: equally populated domains and subdomains form spaced islands, not rows',()=>{
  const points=Array.from({length:12*12*4},(_,i)=>{
    const group=Math.floor(i/4)
    return point(String(i),'root'+Math.floor(group/12)+'/branch'+group)
  })
  const graph=layoutPoints(points,tree)
  verify(graph,points.length)
  function nearestGaps(areas) {
    assert.equal(areas.length,12)
    for (const key of ['x','y']) assert.ok(new Set(areas.map(a=>a[key])).size>areas.length/2)
    return areas.map(a=>{
      const gaps=areas.filter(b=>b!==a).map(b=>Math.max(b.left-a.right,a.left-b.right,b.top-a.bottom,a.top-b.bottom))
      return Math.min(...gaps)/Math.min(a.right-a.left,a.bottom-a.top)
    })
  }
  const domains=nearestGaps(graph.regions)
  const siblings=nearestGaps(graph.groups.filter(g=>g.region==='root0'))
  assert.ok(Math.min(...domains)>=.15)
  assert.ok(Math.min(...siblings)>0)
  assert.ok(Math.max(...siblings)<Math.min(...domains),'nearby siblings should read as a family')
  assert.deepEqual(layoutPoints(points,tree,graph),graph)
})

test('map layout: irregular clusters preserve clearance and repeat without a cached layout',()=>{
  const points=Array.from({length:96},(_,i)=>point('id'+i,'science/math',{
    references:i ? [{target:'id'+(i-1)}] : [],
  }))
  const first=layoutPoints(points,tree)
  verify(first,points.length)
  const dots=[...first.dots.values()]
  // A rectangular or uniformly staggered lattice would repeat most rows and columns.
  assert.ok(new Set(dots.map(p=>p.x)).size>points.length/2)
  assert.ok(new Set(dots.map(p=>p.y)).size>points.length/2)
  for (const [i,a] of dots.entries()) {
    for (const b of dots.slice(0,i)) assert.ok(Math.hypot(a.x-b.x,a.y-b.y)>100)
  }
  assert.deepEqual(layoutPoints(points,tree),first)
})

for (const size of [500,5000]) {
  test('map layout: '+size+' points retain coordinates through edits, reordering and ten additions',()=>{
    const points=Array.from({length:size+10},(_,i)=>point(String(i),'root'+(i%6)+'/group'+(i%54),{
      references:[{target:String(i-54)},{target:String(i-1)}],
    }))
    const first=layoutPoints(points.slice(0,size),tree)
    const updated=layoutPoints(points.toReversed().map(p=>({...p,description:'updated',references:[]})),tree,first)
    verify(updated,size+10)
    assert.equal(updated.regions.length,6)
    assert.equal(updated.groups.length,54)
    for (const [id,old] of first.dots) {
      assert.deepEqual(position(updated,id),[old.x,old.y])
      assert.equal(updated.dots.get(id).point.description,'updated')
      assert.equal(old.point.description,undefined)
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

test('map layout: all empty level-1 and level-2 pages appear as zero-member islands',()=>{
  const pages=[
    {id:'physics',title:'物理',parent:null,position:1,revision:1},
    {id:'optics',title:'光学',parent:'physics',position:1,revision:1},
    {id:'lenses',title:'透镜',parent:'optics',position:1,revision:1},
    {id:'history',title:'历史',parent:null,position:2,revision:1},
    {id:'notes',title:'杂记',parent:null,position:3,revision:1},
  ]
  const byId=new Map(pages.map(p=>[p.id,p]))
  const pageTree={
    notes:{value:pages},
    path(id) {
      const chain=[]
      let cur=byId.get(id)
      while (cur) { chain.unshift(cur); cur=cur.parent ? byId.get(cur.parent) : undefined }
      return chain
    },
  }
  const empty=layoutPoints([],pageTree)
  verify(empty,0)
  assert.deepEqual(empty.regions.map(r=>r.id).sort(),['history','notes','physics'])
  assert.deepEqual(empty.groups.map(g=>g.id),['optics'])
  assert.equal(empty.regions.every(r=>r.members.length===0),true)
  assert.equal(empty.groups[0].members.length,0)

  const populated=layoutPoints([point('p1','physics'),point('p2','optics')],pageTree,empty)
  verify(populated,2)
  assert.equal(populated.dots.get('p1').region,'physics')
  assert.equal(populated.dots.get('p1').group,null)
  assert.equal(populated.dots.get('p2').region,'physics')
  assert.equal(populated.dots.get('p2').group,'optics')
  assert.deepEqual(populated.groups.map(g=>g.id),['optics'])
})
