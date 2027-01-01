import type { KnowledgePoint } from './points'
import { shorelines } from './mapClouds.ts'

export type Position = { x:number; y:number }
export type PlacedPoint = Position & { point:KnowledgePoint; region:string|null; group:string|null }
export type Area = Position & {
  id:string; name:string; region:string; members:string[]
  left:number; right:number; top:number; bottom:number
}
export type Layout = { dots:Map<string,PlacedPoint>; regions:Area[]; groups:Area[]; direct?:Area[] }

const dx=184, dy=132, groupTitle=40, regionTitle=56, inset=24

function area(id:string, name:string, region=id):Area {
  return {id,name,region,members:[],left:0,right:0,top:0,bottom:0,x:0,y:0}
}

function move(box:Area, x:number, y:number) {
  box.left+=x; box.right+=x
  box.top+=y; box.bottom+=y
  box.x=(box.left+box.right)/2
  box.y=(box.top+box.bottom)/2
}

// Compare the visible gap to half the mean width along the line of centres.
// Coast vertices are local to their boxes; labels can be off-centre.
function distant(a:Position[],b:Position[],x:number,y:number) {
  const length=Math.hypot(x,y)
  function width(rim:Position[]) {
    let min=Infinity,max=-Infinity
    for(const p of rim){
      const d=p.x*x+p.y*y
      min=Math.min(min,d);max=Math.max(max,d)
    }
    return (max-min)/length
  }
  const limit=((width(a)+width(b))/4)**2
  for(const p of a)for(const q of b){
    if((x+q.x-p.x)**2+(y+q.y-p.y)**2<=limit)return false
  }
  return true
}

// Build an archipelago around the largest area, not a row of tiles. The
// grid is only a collision index. A stable golden-angle walk avoids lanes,
// while the gutter scales with the island rather than disappearing at 5k.
function pack(boxes:Area[], previous:Map<string,Area>, options:{parent?:Area; rims?:Map<Area,Position[]>}) {
  const {parent,rims}=options
  const siblings=!rims
  const cell=52, goldenAngle=Math.PI*(3-Math.sqrt(5))
  const left=parent ? parent.left+inset : 0, top=parent ? parent.top+regionTitle : 0
  const rows=new Map<number,Set<number>>()
  const items=boxes.map(box=>{
    const margin=Math.max(siblings?16:56,Math.min(box.right,box.bottom)*(siblings ? .035 : .20))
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
  const placed:Area[]=[]
  function place(box:Area,x:number,y:number,w:number,h:number) {
    move(box,x*cell,y*cell)
    if(rims)placed.push(box)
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
  // Pull a new island towards its nearest settled neighbour, one free grid
  // step at a time. A retained position or an intervening island wins.
  function tighten(box:Area,x:number,y:number,w:number,h:number) {
    if(!rims || !placed.length)return {x,y}
    const cx=x*cell+box.right/2,cy=y*cell+box.bottom/2
    let nearest=placed[0],best=Infinity
    for(const other of placed){
      const gapX=Math.max(other.left-x*cell-box.right,x*cell-other.right,0)
      const gapY=Math.max(other.top-y*cell-box.bottom,y*cell-other.bottom,0)
      const distance=gapX*gapX+gapY*gapY
      if(distance<best){nearest=other;best=distance}
    }
    const dx=nearest.x-cx,dy=nearest.y-cy
    const distance=Math.max(Math.abs(dx),Math.abs(dy))
    let sx=0,sy=0
    for(let step=1;step*cell<distance;step++){
      if(!distant(rims.get(box)!,rims.get(nearest)!,dx-sx*cell,dy-sy*cell))break
      const nx=Math.round(step*dx/distance),ny=Math.round(step*dy/distance)
      if(anchored&&(x+nx<0||y+ny<0))break
      if(!free(x+nx,y+ny,w,h))break
      sx=nx;sy=ny
    }
    return {x:x+sx,y:y+sy}
  }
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
      const slot=tighten(box,x,y,w,h)
      place(box,slot.x,slot.y,w,h)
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
    // Stagger the grid and vary each point by address, not by line, status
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
}

// Root articles and TODOs have positions, never a synthetic island. Reserve previous
// positions first, then look outward from the citing islands' centroid.
function placeOutside(dots:Map<string,PlacedPoint>, regions:Area[], previous?:Layout) {
  const loose=[...dots.values()].filter(d=>d.region===null)
  if (!loose.length) return
  const occupied=new Set<string>()
  const origins=new Map<string,{x:number;y:number;n:number}>()
  const key=(x:number,y:number)=>x+':'+y
  for (const r of regions) {
    for (let y=Math.floor(r.top/dy);y<=Math.ceil(r.bottom/dy);y++) {
      for (let x=Math.floor(r.left/dx);x<=Math.ceil(r.right/dx);x++) occupied.add(key(x,y))
    }
  }
  for (const dot of dots.values()) {
    if (dot.region===null) continue
    for (const {target} of dot.point.references) {
      if (dots.get(target)?.region!==null) continue
      const center=origins.get(target) ?? {x:0,y:0,n:0}
      center.x+=dot.x;center.y+=dot.y;center.n++
      origins.set(target,center)
    }
  }
  const pending:PlacedPoint[]=[]
  for (const dot of loose) {
    const old=previous?.dots.get(dot.point.id)
    if (old?.region===null) {
      const cell=key(Math.round(old.x/dx),Math.round(old.y/dy))
      if (!occupied.has(cell)) {
        occupied.add(cell)
        dot.x=old.x;dot.y=old.y
        continue
      }
    }
    pending.push(dot)
  }
  const cursors=new Map<string,number>()
  const middle=regions[0] ?? {x:0,y:0}
  for (const dot of pending.sort((a,b)=>a.point.id.localeCompare(b.point.id))) {
    const origin=origins.get(dot.point.id)
    const cx=Math.round((origin ? origin.x/origin.n : middle.x)/dx)
    const cy=Math.round((origin ? origin.y/origin.n : middle.y)/dy)
    const start=key(cx,cy)
    let i=cursors.get(start) ?? 0
    for (;;) {
      const angle=i*Math.PI*(3-Math.sqrt(5)), radius=.47*Math.sqrt(i++)
      const x=cx+Math.round(Math.cos(angle)*radius)
      const y=cy+Math.round(Math.sin(angle)*radius)
      if (occupied.has(key(x,y))) continue
      occupied.add(key(x,y))
      cursors.set(start,i)
      dot.x=x*dx+Math.sin(angle)*22
      dot.y=y*dy+Math.cos(angle)*13
      break
    }
  }
}

export function layoutPoints(points:readonly KnowledgePoint[], directories:readonly string[], previous?:Layout) {
  const regions=new Map<string,Area>(), groups=new Map<string,Area>(), directs=new Map<string,Area>()
  const children=new Map<string,Area[]>()
  const dots=new Map<string,PlacedPoint>()
  const neighbours=new Map<string,string[]>()
  const oldBoxes=new Map([
    ...(previous?.groups ?? []).map(group=>[group.id,group] as const),
    ...(previous?.direct ?? []).map(box=>[box.id,box] as const),
  ])
  const oldRegions=new Map(previous?.regions.map(region=>[region.id,region]))

  function ensureRegion(id:string, name:string) {
    let region=regions.get(id)
    if (!region) {
      region=area(id,name)
      regions.set(id,region)
      children.set(id,[])
    }
    return region
  }

  function ensureGroup(id:string, name:string, regionId:string) {
    let group=groups.get(id)
    if (!group) {
      group=area(id,name,regionId)
      groups.set(id,group)
      children.get(regionId)!.push(group)
    }
    return group
  }

  for (const point of points) {
    const path='path' in point ? point.path : ''
    const first=path.indexOf('/')
    if (first<0) {
      dots.set(point.id,{point,region:null,group:null,x:0,y:0})
      continue
    }
    const regionId=path.slice(0,first)
    const region=ensureRegion(regionId,regionId)
    region.members.push(point.id)
    const second=path.indexOf('/',first+1)
    if (second>0) {
      const group=ensureGroup(path.slice(0,second),path.slice(first+1,second),regionId)
      group.members.push(point.id)
      dots.set(point.id,{point,region:regionId,group:group.id,x:0,y:0})
    } else {
      const directId='@'+regionId
      let box=directs.get(directId)
      if (!box) {
        box=area(directId,regionId,regionId)
        directs.set(directId,box)
        children.get(regionId)!.push(box)
      }
      box.members.push(point.id)
      dots.set(point.id,{point,region:regionId,group:null,x:0,y:0})
    }
    neighbours.set(point.id,[])
  }

  // Include empty islands, but not articles or deeper subdirectories.
  for (const path of directories) {
    const [region,group,child]=path.split('/',3)
    if (child) continue
    ensureRegion(region,region)
    if (group) ensureGroup(path,group,region)
  }

  for (const point of points) {
    const self=dots.get(point.id)!
    if (self.region===null) continue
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
    const {width,height}=pack(list,oldBoxes,{parent:oldRegions.get(region.id)})
    region.right=width+2*inset
    region.bottom=height+regionTitle+inset
    for (const box of list) {
      move(box,inset,regionTitle)
      fillGroup(box,previous,oldBoxes.get(box.id),dots,neighbours,directs.has(box.id))
    }
  }
  // Build each coastline just once in local coordinates, before translating
  // the whole family. The renderer uses exactly the same outlines.
  const all=[...regions.values()]
  const graph={dots,regions:all,groups:[...groups.values()],direct:[...directs.values()]}
  const coasts=shorelines(graph)
  pack(all,oldRegions,{rims:new Map(coasts.regions.map(s=>[s.area,s.rim]))})
  for (const region of all) {
    const list=children.get(region.id)!
    for (const box of list) {
      move(box,region.left,region.top)
      for(const id of box.members){
        const dot=dots.get(id)!
        dot.x+=region.left;dot.y+=region.top
        if(box.members.length===1){box.x=dot.x;box.y=dot.y}
      }
    }
    if (list.length===1) { region.x=list[0].x; region.y=list[0].y }
  }
  placeOutside(dots,all,previous)
  return {...graph,coasts}
}

// A retained layout owns the latest point data as well as its coordinates.
// Do not repack islands or rebuild their coastlines for text and edge changes.
export function updateMap(layout:Layout,points:readonly KnowledgePoint[],directories:readonly string[]) {
  if (layout.dots.size!==points.length || points.some(p=>!layout.dots.has(p.id))) return 'layout'
  const areas=new Set([...layout.regions,...layout.groups].map(a=>a.id))
  if (areas.size!==directories.length || directories.some(path=>!areas.has(path))) return 'layout'
  let edges=false
  for (const p of points) {
    const dot=layout.dots.get(p.id)!
    const old=dot.point.references
    if (!edges && (old.length!==p.references.length || old.some((link,i)=>
      link.target!==p.references[i].target || link.line!==p.references[i].line))) edges=true
    dot.point=p
  }
  return edges?'edges':'content'
}
