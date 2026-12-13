import type { KnowledgePoint } from './points'
import type { PageTreeState } from './tree'

export type Position = { x:number; y:number }
export type PlacedPoint = Position & { point:KnowledgePoint; region:string; group:string }
export type Area = Position & {
  id:string; name:string; region:string; members:string[]
  left:number; right:number; top:number; bottom:number
}
export type Layout = { dots:Map<string,PlacedPoint>; regions:Area[]; groups:Area[] }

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

// Pack both levels in coarse cells, with the original rectangle as first
// choice. Reuse holes after a move or expansion; a skyline alone would leave
// them below the next rows and stretch the map on each round of growth.
function pack(boxes:Area[], previous:Map<string,Area>, gap:number, parent?:Area) {
  const cell=52
  const left=parent ? parent.left+inset : 0, top=parent ? parent.top+regionTitle : 0
  let total=0, width=0, height=0, columns=0
  const items=boxes.map(box=>{
    const w=Math.ceil((box.right+gap)/cell), h=Math.ceil((box.bottom+gap)/cell)
    total+=w*h
    columns=Math.max(columns,w)
    const old=previous.get(box.id)
    if (!old || old.region!==box.region) return {box,w,h}
    const x=(old.left-left)/cell, y=(old.top-top)/cell
    const fits=box.right<=old.right-old.left && box.bottom<=old.bottom-old.top
    if (fits) columns=Math.max(columns,x+w)
    return {box,w,h,prior:{x,y,fits}}
  })
  columns=Math.max(columns,Math.ceil(Math.sqrt(total*(parent ? 1.85 : 1.7))))
  const rows:Uint32Array[]=[]
  function place(box:Area, w:number, h:number, x:number, y:number) {
    move(box,x*cell,y*cell)
    width=Math.max(width,box.right)
    height=Math.max(height,box.bottom)
    for (let r=y;r<y+h;r++) {
      rows[r] ??= new Uint32Array(columns)
      rows[r].fill(x+w,x,x+w)
    }
  }
  // Occupied cells hold the right edge of their owner, so a scan can
  // skip the whole blocking rectangle rather than testing every offset.
  function blocker(x:number, y:number, w:number, h:number) {
    for (let r=y;r<y+h && r<rows.length;r++) {
      const row=rows[r]
      if (row) for (let c=x;c<x+w;c++) if (row[c]) return row[c]
    }
    return 0
  }
  const pending:typeof items=[]
  for (const item of items) {
    const {box,w,h,prior}=item
    if (prior?.fits) place(box,w,h,prior.x,prior.y)
    else pending.push(item)
  }
  pending.sort((a,b)=>b.h-a.h || b.w-a.w || a.box.id.localeCompare(b.box.id))
  let cursor=0, lastWidth=0, lastHeight=0
  for (const {box,w,h,prior} of pending) {
    if (prior && prior.x+w<=columns && !blocker(prior.x,prior.y,w,h)) {
      place(box,w,h,prior.x,prior.y)
      continue
    }
    // Equal-sized areas share a forward-only scan through the free cells.
    if (w!==lastWidth || h!==lastHeight) cursor=0
    lastWidth=w; lastHeight=h
    for (;;) {
      const x=cursor%columns, y=Math.floor(cursor/columns)
      if (x+w>columns) { cursor+=columns-x; continue }
      const next=blocker(x,y,w,h)
      if (next) { cursor+=next-x; continue }
      place(box,w,h,x,y)
      cursor+=w
      break
    }
  }
  return {width,height}
}

function sizeGroup(group:Area, old?:Area) {
  const count=group.members.length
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
                   dots:Map<string,PlacedPoint>, neighbours:Map<string,string[]>) {
  const cols=(group.right-group.left)/dx
  const rows=(group.bottom-group.top-groupTitle)/dy
  const used=new Uint8Array(cols*rows)
  const slots=new Map<string,number>()
  function put(id:string, slot:number) {
    slots.set(id,slot)
    used[slot]=1
    const dot=dots.get(id)!
    dot.x=group.left+(slot%cols+0.5)*dx
    dot.y=group.top+groupTitle+(Math.floor(slot/cols)+0.5)*dy
  }
  if (previous && old) {
    for (const id of group.members) {
      const prior=previous.dots.get(id)
      if (prior?.group!==group.id) continue
      const col=Math.floor((prior.x-old.left)/dx), row=Math.floor((prior.y-old.top-groupTitle)/dy)
      if (col<cols && row<rows) put(id,row*cols+col)
    }
  }
  // Try adjacent slots of already placed references, then consume the
  // first remaining hole. The fallback cursor only walks the grid once.
  let cursor=0
  next: for (const id of group.members) {
    if (slots.has(id)) continue
    for (const other of neighbours.get(id)!) {
      const slot=slots.get(other)
      if (slot===undefined) continue
      for (const candidate of [slot+1,slot-1,slot+cols,slot-cols]) {
        if (used[candidate]!==0 || Math.abs(candidate%cols-slot%cols)>1) continue
        put(id,candidate)
        continue next
      }
    }
    while (used[cursor]) cursor++
    put(id,cursor)
  }
  if (group.members.length===1) {
    const dot=dots.get(group.members[0])!
    group.x=dot.x; group.y=dot.y
  }
}

export function layoutPoints(points:readonly KnowledgePoint[], tree:Pick<PageTreeState,'path'>, previous?:Layout):Layout {
  const regions=new Map<string,Area>(), groups=new Map<string,Area>()
  const children=new Map<string,Area[]>()
  const dots=new Map<string,PlacedPoint>()
  const neighbours=new Map<string,string[]>()
  const oldGroups=new Map(previous?.groups.map(group=>[group.id,group]))
  const oldRegions=new Map(previous?.regions.map(region=>[region.id,region]))

  for (const point of points) {
    const note=point.home ?? point.bindings.find(b=>b.state==='ok')?.note
    const [root,branch]=note ? tree.path(note) : []
    const regionId=root?.id ?? unassigned
    const groupId=branch?.id ?? '@'+regionId
    if (!regions.has(regionId)) {
      regions.set(regionId,area(regionId,root?.title ?? '未分类'))
      children.set(regionId,[])
    }
    if (!groups.has(groupId)) {
      const group=area(groupId,branch?.title ?? root?.title ?? '未分类',regionId)
      groups.set(groupId,group)
      children.get(regionId)!.push(group)
    }
    regions.get(regionId)!.members.push(point.id)
    groups.get(groupId)!.members.push(point.id)
    dots.set(point.id,{point,region:regionId,group:groupId,x:0,y:0})
    neighbours.set(point.id,[])
  }
  for (const point of points) {
    for (const {target} of point.references) {
      if (point.id===target || dots.get(target)?.group!==dots.get(point.id)!.group) continue
      neighbours.get(point.id)!.push(target)
      neighbours.get(target)!.push(point.id)
    }
  }
  for (const group of groups.values()) sizeGroup(group,oldGroups.get(group.id))
  for (const region of regions.values()) {
    const {width,height}=pack(children.get(region.id)!,oldGroups,24,oldRegions.get(region.id))
    region.right=width+2*inset
    region.bottom=height+regionTitle+inset
  }
  const all=[...regions.values()]
  pack(all,oldRegions,56)
  for (const region of all) {
    const list=children.get(region.id)!
    for (const group of list) {
      move(group,region.left+inset,region.top+regionTitle)
      fillGroup(group,previous,oldGroups.get(group.id),dots,neighbours)
    }
    if (list.length===1) { region.x=list[0].x; region.y=list[0].y }
  }
  return {dots,regions:all,groups:[...groups.values()]}
}
