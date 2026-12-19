import type { KnowledgePoint } from './points'
import type { PageTreeState } from './tree'

export type Position = { x:number; y:number }
export type PlacedPoint = Position & { point:KnowledgePoint; region:string; group:string|null }
export type Area = Position & {
  id:string; name:string; region:string; members:string[]
  left:number; right:number; top:number; bottom:number
  pinned?:boolean
}
export type Layout = { dots:Map<string,PlacedPoint>; regions:Area[]; groups:Area[]; direct?:Area[] }

const dx=184, dy=132, groupTitle=40, regionTitle=56, inset=24
const unassigned='@unassigned'

function area(id:string, name:string, region=id):Area {
  return {id,name,region,members:[],left:0,right:0,top:0,bottom:0,x:0,y:0}
}

function move(box:Area, x:number, y:number) {
  box.left+=x; box.right+=x
  box.top+=y; box.bottom+=y
  box.x=(box.left+box.right)/2
  box.y=(box.top+box.bottom)/2
}

// Build an archipelago around the largest area, not a row of tiles. The
// grid is only a collision index. A stable golden-angle walk avoids lanes,
// while the gutter scales with the island rather than disappearing at 5k.
function pack(boxes:Area[], previous:Map<string,Area>, level:'region'|'group', parent?:Area) {
  const siblings=level==='group'
  const cell=52, goldenAngle=Math.PI*(3-Math.sqrt(5))
  const left=parent ? parent.left+inset : 0, top=parent ? parent.top+regionTitle : 0
  const rows=new Map<number,Set<number>>()
  const items=boxes.map(box=>{
    const margin=Math.max(siblings?16:56,Math.min(box.right,box.bottom)*(siblings ? .035 : .27))
    const w=Math.ceil((box.right+margin)/cell),h=Math.ceil((box.bottom+margin)/cell)
    const old=previous.get(box.id)
    if (!old || old.region!==box.region) return {box,w,h}
    const x=(old.left-left)/cell,y=(old.top-top)/cell
    const fits=box.right<=old.right-old.left && box.bottom<=old.bottom-old.top
    return {box,w,h,prior:{x,y,fits}}
  })
  function free(x:number,y:number,w:number,h:number) {
    for (let r=y;r<y+h;r++) {
      const row=rows.get(r)
      if (row) for (let c=x;c<x+w;c++) if (row.has(c)) return false
    }
    return true
  }
  let minX=Infinity,minY=Infinity,right=-Infinity,bottom=-Infinity
  function place(box:Area,x:number,y:number,w:number,h:number) {
    move(box,x*cell,y*cell)
    minX=Math.min(minX,box.left);minY=Math.min(minY,box.top)
    right=Math.max(right,box.right);bottom=Math.max(bottom,box.bottom)
    for (let r=y;r<y+h;r++) {
      let row=rows.get(r)
      if (!row) rows.set(r,row=new Set())
      for (let c=x;c<x+w;c++) row.add(c)
    }
  }
  const pending:typeof items=[]
  for (const item of items) {
    const {box,w,h,prior}=item
    if (prior?.fits) place(box,prior.x,prior.y,w,h)
    else pending.push(item)
  }
  const anchored=rows.size>0
  const ox=anchored?(minX+right)/(2*cell):0,oy=anchored?(minY+bottom)/(2*cell):0
  pending.sort((a,b)=>b.w*b.h-a.w*a.h || b.w-a.w || a.box.id.localeCompare(b.box.id))
  let cursor=0,lastWidth=0,lastHeight=0
  for (const {box,w,h,prior} of pending) {
    if (prior && free(prior.x,prior.y,w,h)) {
      place(box,prior.x,prior.y,w,h)
      continue
    }
    // Equal-size patches share a cursor; a failed candidate cannot become
    // free later in this pass, even for thousands of singleton areas.
    if (w!==lastWidth || h!==lastHeight) cursor=0
    lastWidth=w; lastHeight=h
    for (;;) {
      const angle=cursor*goldenAngle+(siblings ? .36 : 1.8)
      const radius=Math.sqrt(cursor++)*Math.min(w,h)*(siblings ? .16 : .33)
      const x=Math.round(ox+Math.cos(angle)*radius*1.36-w/2)
      const y=Math.round(oy+Math.sin(angle)*radius-h/2)
      if (anchored && (x<0 || y<0)) continue
      if (!free(x,y,w,h)) continue
      place(box,x,y,w,h)
      break
    }
  }
  if (!boxes.length) return {width:0,height:0}
  // Keep most of the breathing room around a family, not between siblings.
  // Padding is in whole cells so a later layout can recover the exact slots.
  const bank=siblings && boxes.length>1 ? Math.ceil(Math.min(right-minX,bottom-minY)*.09/cell)*cell : 0
  if (anchored) return {width:right+Math.min(bank,minX),height:bottom+Math.min(bank,minY)}
  for (const box of boxes) move(box,bank-minX,bank-minY)
  return {width:right-minX+2*bank,height:bottom-minY+2*bank}
}

function sizeGroup(group:Area, old?:Area) {
  const count=group.members.length
  if (!count) {
    group.right=dx
    group.bottom=dy+groupTitle
    return
  }
  // Reserve roughly one row for additions. Reclaim mostly empty areas
  // after large moves instead of permanently reserving their high-water mark.
  const spare=count<4 ? 0 : Math.ceil(Math.sqrt(count))
  let cols=Math.ceil(Math.sqrt(count+spare)), rows=Math.ceil((count+spare)/cols)
  if (old) {
    const w=(old.right-old.left)/dx, h=(old.bottom-old.top-groupTitle)/dy
    if (count<=w*h && w*h<=4*count) { cols=w; rows=h }
  }
  group.right=cols*dx
  group.bottom=rows*dy+groupTitle
}

function fillGroup(group:Area, previous:Layout|undefined, old:Area|undefined,
                   dots:Map<string,PlacedPoint>, neighbours:Map<string,string[]>, direct=false) {
  if (!group.members.length) return
  const cols=(group.right-group.left)/dx
  const rows=(group.bottom-group.top-groupTitle)/dy
  const used=new Uint8Array(cols*rows)
  const slots=new Map<string,number>()
  function put(id:string, slot:number) {
    slots.set(id,slot)
    used[slot]=1
    const dot=dots.get(id)!
    const col=slot%cols, row=Math.floor(slot/cols)
    // Stagger the grid and vary each point by stable ID, not by visit, status
    // or insertion order. Offsets stay within ±50/±26, so the old slot is
    // recoverable by division and neighbours stay over 100 units apart.
    let hash=2166136261
    for (let i=0;i<id.length;i++) hash=Math.imul(hash^id.charCodeAt(i),16777619)
    const offsetX=(row%2 ? 29 : -29)+(hash>>>0)%43-21
    const offsetY=(col%2 ? 11 : -11)+(hash>>>8)%31-15
    dot.x=group.left+(col+0.5)*dx+offsetX
    dot.y=group.top+groupTitle+(row+0.5)*dy+offsetY
  }
  if (previous && old) {
    for (const id of group.members) {
      const prior=previous.dots.get(id)
      const same=direct ? prior?.region===group.region && prior.group===null : prior?.group===group.id
      if (!same || !prior) continue
      const col=Math.floor((prior.x-old.left)/dx), row=Math.floor((prior.y-old.top-groupTitle)/dy)
      if (col<cols && row<rows) put(id,row*cols+col)
    }
  }
  // Fill from the centre so spare capacity rounds off the cluster rather
  // than leaving a ragged last row. Linked neighbours still take priority.
  function radiusSquared(slot:number) {
    const x=(slot%cols+0.5)/cols-0.5
    const y=(Math.floor(slot/cols)+0.5)/rows-0.5
    return x*x+y*y
  }
  const free=Array.from(used.keys()).filter(slot=>!used[slot]).sort((a,b)=>radiusSquared(a)-radiusSquared(b))
  let cursor=0
  next: for (const id of group.members) {
    if (slots.has(id)) continue
    for (const other of neighbours.get(id)!) {
      const slot=slots.get(other)
      if (slot===undefined) continue
      const col=slot%cols
      let best=-1
      for (const candidate of [col ? slot-1 : -1,col+1<cols ? slot+1 : -1,slot-cols,slot+cols]) {
        if (used[candidate]===0 && (best<0 || radiusSquared(candidate)<radiusSquared(best))) best=candidate
      }
      if (best>=0) {
        put(id,best)
        continue next
      }
    }
    while (used[free[cursor]]) cursor++
    put(id,free[cursor])
  }
  if (group.members.length===1) {
    const dot=dots.get(group.members[0])!
    group.x=dot.x; group.y=dot.y
  }
}

export function layoutPoints(points:readonly KnowledgePoint[], tree:Pick<PageTreeState,'path'> & Partial<Pick<PageTreeState,'notes'>>, previous?:Layout):Layout {
  const regions=new Map<string,Area>(), groups=new Map<string,Area>(), directs=new Map<string,Area>()
  const children=new Map<string,Area[]>()
  const dots=new Map<string,PlacedPoint>()
  const neighbours=new Map<string,string[]>()
  const oldBoxes=new Map([
    ...(previous?.groups ?? []).map(group=>[group.id,group] as const),
    ...(previous?.direct ?? []).map(box=>[box.id,box] as const),
  ])
  const oldRegions=new Map(previous?.regions.map(region=>[region.id,region]))

  function ensureRegion(id:string, name:string, pinned=false) {
    let region=regions.get(id)
    if (!region) {
      region=area(id,name)
      regions.set(id,region)
      children.set(id,[])
    }
    if (pinned) region.pinned=true
    return region
  }

  function ensureGroup(id:string, name:string, regionId:string, pinned=false) {
    let group=groups.get(id)
    if (!group) {
      group=area(id,name,regionId)
      groups.set(id,group)
      children.get(regionId)!.push(group)
    }
    if (pinned) group.pinned=true
    return group
  }

  for (const point of points) {
    const note=point.home ?? point.bindings.find(b=>b.state==='ok')?.note
    const [root,branch]=note ? tree.path(note) : []
    const regionId=root?.id ?? unassigned
    const region=ensureRegion(regionId,root?.title ?? '未分类',!!root?.island)
    region.members.push(point.id)
    if (branch) {
      const group=ensureGroup(branch.id,branch.title,regionId,!!branch.island)
      group.members.push(point.id)
      dots.set(point.id,{point,region:regionId,group:branch.id,x:0,y:0})
    } else {
      const directId='@'+regionId
      let box=directs.get(directId)
      if (!box) {
        box=area(directId,root?.title ?? '未分类',regionId)
        directs.set(directId,box)
        children.get(regionId)!.push(box)
      }
      box.members.push(point.id)
      dots.set(point.id,{point,region:regionId,group:null,x:0,y:0})
    }
    neighbours.set(point.id,[])
  }

  for (const page of tree.notes?.value ?? []) {
    if (!page.island) continue
    const [root,branch]=tree.path(page.id)
    if (!root) continue
    ensureRegion(root.id,root.title,true)
    if (branch && page.id===branch.id) {
      ensureGroup(branch.id,branch.title,root.id,true)
    }
  }

  for (const point of points) {
    const self=dots.get(point.id)!
    for (const {target} of point.references) {
      const other=dots.get(target)
      if (point.id===target || !other || other.region!==self.region || other.group!==self.group) continue
      neighbours.get(point.id)!.push(target)
      neighbours.get(target)!.push(point.id)
    }
  }
  for (const group of groups.values()) sizeGroup(group,oldBoxes.get(group.id))
  for (const box of directs.values()) sizeGroup(box,oldBoxes.get(box.id))
  for (const region of regions.values()) {
    const list=children.get(region.id)!
    if (!list.length) {
      region.right=Math.round(dx*1.4)+2*inset
      region.bottom=Math.round(dy*1.3)+regionTitle+inset
      continue
    }
    const {width,height}=pack(list,oldBoxes,'group',oldRegions.get(region.id))
    region.right=width+2*inset
    region.bottom=height+regionTitle+inset
  }
  const all=[...regions.values()]
  pack(all,oldRegions,'region')
  for (const region of all) {
    const list=children.get(region.id)!
    for (const box of list) {
      move(box,region.left+inset,region.top+regionTitle)
      fillGroup(box,previous,oldBoxes.get(box.id),dots,neighbours,directs.has(box.id))
    }
    if (list.length===1) { region.x=list[0].x; region.y=list[0].y }
  }
  return {dots,regions:all,groups:[...groups.values()],direct:[...directs.values()]}
}
