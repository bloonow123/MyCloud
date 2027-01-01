import test from 'node:test'
import assert from 'node:assert/strict'
import { connections } from '../src/citations.ts'
import { layoutPoints, updateMap } from '../src/mapLayout.ts'
import { mapPoints, isLit } from '../src/points.ts'

// Spatial tests use short, unique labels as ephemeral keys. Address and
// edge resolution are exercised independently with real Markdown paths.
const point = (id,dir,fields={})=>({id,name:id,path:dir?dir+'/article.md':'article.md',line:1,endLine:3,references:[],...fields})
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

test('map layout: directory levels alone determine islands; root notes and TODOs stay visible outside',()=>{
  const entries=mapPoints([
    point('automatic','science/math/algebra'),point('assigned','arts/math'),
    point('direct','science'),point('root',''),
  ],['待学习'])
  const graph=layoutPoints(entries,[])
  verify(graph,entries.length)
  const [a,b,c,d,e]=entries.map(p=>graph.dots.get(p.id))
  assert.equal(a.group,'science/math')
  assert.equal(a.region,'science')
  assert.equal(b.group,'arts/math')
  assert.equal(c.region,'science')
  assert.equal(c.group,null)
  assert.equal(d.region,null)
  assert.equal(e.region,null)
  assert.equal(isLit(d.point),true)
  assert.equal(isLit(e.point),false)
  assert.equal(graph.regions.length,2)
  const single=layoutPoints(entries.slice(0,1),[])
  assert.deepEqual(position(single,entries[0].id),[single.regions[0].x,single.regions[0].y])
})

test('map: same names across files, duplicate TODOs and repeated/self links never merge identities',()=>{
  const one='数学/数值计算/甲.md', two='计算机/数值计算/乙.md'
  const edge=(path,line)=>({path,name:'误差',line})
  const a={path:one,name:'误差',line:1,endLine:7,references:[edge(two,2),edge(two,4),edge(one,5)]}
  const b={path:two,name:'误差',line:1,endLine:7,references:[edge(one,3)]}
  const points=mapPoints([a,b],['误差','误差'])
  const graph=layoutPoints(points,[])
  verify(graph,4)
  for (const level of ['point','group','region']) {
    const edges=connections(graph,level)
    assert.equal(edges.length,2)
    assert.deepEqual(edges[0].items.map(x=>x.link.line),[2,4])
    assert.equal(edges[0].items[0].from,points[0].id)
    assert.equal(edges[0].items[0].link.target,points[1].id)
  }
})

test('map: content and citation changes retain the same geometry, only membership requires a layout',()=>{
  const dirs=['数学','数学/计算']
  const nodes=[point('甲','数学/计算'),point('乙','数学/计算')]
  const graph=layoutPoints(nodes,dirs)
  const previous=graph.dots.get('甲')
  assert.equal(updateMap(graph,[{...nodes[0],line:11},nodes[1]],dirs),'content')
  assert.equal(previous.point.line,11)
  const cited={...nodes[0],references:[{target:'乙',line:6}]}
  assert.equal(updateMap(graph,[cited,nodes[1]],dirs),'edges')
  assert.equal(connections(graph,'point')[0].items[0].link.line,6)
  assert.equal(previous,graph.dots.get('甲'))
  assert.equal(updateMap(graph,nodes.slice(1),dirs),'layout')
  assert.equal(updateMap(graph,nodes,[...dirs,'新领域']),'layout')
})

test('map layout: reserve old positions and choose a local slot next to an explicit neighbour',()=>{
  const peers=['a','b','c','d','e','f','g'].map(id=>point(id,'science'))
  const first=layoutPoints(peers,[])
  const next=layoutPoints([...peers,point('h','science',{references:[{target:'e'}]})],[],first)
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
  const graph=layoutPoints(points,[])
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
  assert.deepEqual(layoutPoints(points,[],graph),graph)
})

test('map layout: irregular domains connect through local gaps of at most half their mean projected width',()=>{
  const dirs=['数据','自然','书籍','工程','历史','艺术','旅行','摄影']
  const graph=layoutPoints([],dirs.flatMap((dir,i)=>[dir,
    ...Array.from({length:[13,11,10,8,7,5,0,1][i]},(_,n)=>dir+'/方向'+n)]))
  verify(graph,0)
  const large=graph.coasts.regions.slice(0,6)
  // Test an actual path of neighbours, not a bound on all pairs or on
  // empty space inside the rectangular allocation.
  function nearby(a,b){
    const dx=b.area.x-a.area.x,dy=b.area.y-a.area.y
    const widths=[a,b].map(({rim})=>{
      const spans=rim.map(p=>(dx*p.x+dy*p.y)/Math.hypot(dx,dy))
      return Math.max(...spans)-Math.min(...spans)
    })
    const gap=Math.min(...a.rim.flatMap(p=>b.rim.map(q=>Math.hypot(dx+q.x-p.x,dy+q.y-p.y))))
    return gap<=(widths[0]+widths[1])/4
  }
  const reached=new Set([large[0]])
  for(const a of reached)for(const b of large)if(!reached.has(b)&&nearby(a,b))reached.add(b)
  assert.equal(reached.size,large.length)
})

test('map layout: irregular clusters preserve clearance and repeat without a cached layout',()=>{
  const points=Array.from({length:96},(_,i)=>point('id'+i,'science/math',{
    references:i ? [{target:'id'+(i-1)}] : [],
  }))
  const first=layoutPoints(points,[])
  verify(first,points.length)
  const dots=[...first.dots.values()]
  // A rectangular or uniformly staggered lattice would repeat most rows and columns.
  assert.ok(new Set(dots.map(p=>p.x)).size>points.length/2)
  assert.ok(new Set(dots.map(p=>p.y)).size>points.length/2)
  for (const [i,a] of dots.entries()) {
    for (const b of dots.slice(0,i)) assert.ok(Math.hypot(a.x-b.x,a.y-b.y)>100)
  }
  assert.deepEqual(layoutPoints(points,[]),first)
})

for (const size of [500,5000]) {
  test('map layout: '+size+' points retain coordinates through edits, reordering and ten additions',()=>{
    const points=Array.from({length:size+10},(_,i)=>point(String(i),'root'+(i%6)+'/group'+(i%54),{
      references:[{target:String(i-54)},{target:String(i-1)}],
    }))
    const first=layoutPoints(points.slice(0,size),[])
    const updated=layoutPoints(points.toReversed().map(p=>({...p,line:99,references:[]})),[],first)
    verify(updated,size+10)
    assert.equal(updated.regions.length,6)
    assert.equal(updated.groups.length,54)
    for (const [id,old] of first.dots) {
      assert.deepEqual(position(updated,id),[old.x,old.y])
      assert.equal(updated.dots.get(id).point.line,99)
      assert.equal(old.point.line,1)
    }
  })
}

test('map layout: expansion and regrouping cannot overlap or move an unaffected region',()=>{
  const original=[point('a','math/vector'),point('b','science/lab'),point('c','math/number')]
  const first=layoutPoints(original,[])
  const extra=Array.from({length:750},(_,i)=>point('item'+i,'math/vector'))
  const expanded=layoutPoints([...original,...extra],[],first)
  verify(expanded,753)
  assert.deepEqual(position(first,'b'),position(expanded,'b'))
  const revised=layoutPoints([...original.slice(1),point('a','arts/vector'),point('item4','arts/vector')],[],expanded)
  verify(revised,4)
  assert.deepEqual(position(first,'b'),position(revised,'b'))
})

test('map layout: repeated growth reuses vacated space instead of stretching the map indefinitely',()=>{
  const points=[]
  let layout
  for (let i=0;i<500;i++) {
    points.push(point(String(i),'root'+(i%6)+'/group'+(i%54)))
    layout=layoutPoints(points,[],layout)
  }
  verify(layout,points.length)
  const footprint=graph=>Math.max(...graph.regions.map(r=>r.right))*Math.max(...graph.regions.map(r=>r.bottom))
  // A loose fragmentation bound, not a browser timing or exact-coordinate test.
  assert.ok(footprint(layout)<4*footprint(layoutPoints(points,[])))
})

test('map layout: empty domains and directions are islands, deeper directories are not',()=>{
  const dirs=['物理','物理/光学','物理/光学/透镜','历史','杂记']
  const empty=layoutPoints([],dirs)
  verify(empty,0)
  assert.deepEqual(empty.regions.map(r=>r.id),['物理','历史','杂记'])
  assert.deepEqual(empty.groups.map(g=>g.id),['物理/光学'])
  assert.equal(empty.regions.every(r=>!r.members.length),true)
  const populated=layoutPoints([point('p1','物理'),point('p2','物理/光学')],dirs,empty)
  verify(populated,2)
  assert.equal(populated.dots.get('p1').region,'物理')
  assert.equal(populated.dots.get('p1').group,null)
  assert.equal(populated.dots.get('p2').group,'物理/光学')
})
