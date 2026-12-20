<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { ListTree, Maximize, Minus, Plus } from '@lucide/vue'
import { layoutPoints, type Area, type Layout, type Position } from './mapLayout'
import { clouds, paintCloud, shorelines, type Cloud } from './mapClouds'
import { connections, type Connection, type Layer } from './citations'
import { isLit, type KnowledgePoint } from './points'
import type { PageTreeState } from './tree'

const props = defineProps<{
  points:readonly KnowledgePoint[]
  selected?:string
  selectedArea?:string
  matches:ReadonlySet<string>|null
  tree:Pick<PageTreeState,'notes'|'path'>
  // The sample map has no details pane. Only it needs the in-canvas card.
  excerpt?:string
  localCount:number
}>()
const emit = defineEmits<{
  select:[id:string]
  selectArea:[id?:string]
  level:[layer:Layer]
  trace:[edges:Connection[]]
}>()
const layers = {region:'领域',group:'方向',point:'知识',excerpt:'原文'}
const levels=Object.keys(layers) as Layer[]
const canvas=ref<HTMLCanvasElement>()
const layout=shallowRef<Layout>({dots:new Map(),regions:[],groups:[]})
const colors=new Map<string,string>()
const coasts=computed(()=>shorelines(layout.value))
const regions=computed(()=>clouds(coasts.value.regions,colors))
const groups=computed(()=>clouds(coasts.value.groups,colors))
const regionEdges=computed(()=>connections(layout.value,'region'))
const groupEdges=computed(()=>connections(layout.value,'group'))
const pointEdges=computed(()=>connections(layout.value,'point'))
// Index by endpoint once per layout, not once per wheel or pointer event.
// Sort the small visible subset by original draw order to preserve hit priority.
const incident=computed(()=>{
  const byId=new Map<string,number[]>()
  pointEdges.value.forEach((edge,index)=>{
    for (const id of [edge.from,edge.to]) {
      const list=byId.get(id)
      if (list) list.push(index)
      else byId.set(id,[index])
    }
  })
  return byId
})
function visibleEdges(centers:Map<string,Position>,focus?:string) {
  const all=pointEdges.value
  if (all.length<256) return all
  const visible=new Set<number>()
  if (centers.size<=120) {
    for (const id of centers.keys()) {
      for (const index of incident.value.get(id) ?? []) {
        const edge=all[index]
        if (edge.from===id && centers.has(edge.to)) visible.add(index)
      }
    }
  }
  if (focus) for (const index of incident.value.get(focus) ?? []) visible.add(index)
  if (hovered?.edge) {
    const index=all.indexOf(hovered.edge)
    if (index>=0) visible.add(index)
  }
  return [...visible].sort((a,b)=>a-b).map(i=>all[i])
}
function edges(level:Layer) {
  return level==='region' ? regionEdges.value : level==='group' ? groupEdges.value : pointEdges.value
}
function summaries(areas:Area[]) {
  return areas.map(area=>{
    let matches=0
    for (const id of area.members) {
      if (props.matches?.has(id)) matches++
    }
    return {area,matches}
  })
}
const hasContent=computed(()=>layout.value.dots.size>0 || layout.value.regions.length>0)
const regionLabels=computed(()=>summaries(layout.value.regions))
const groupLabels=computed(()=>summaries(layout.value.groups))

// depth is continuous even when two layers share the same fit scale. Only
// the dominant layer supplies hits, citation lists and excerpt requests.
type View = Position & {z:number; depth:number}
const view=shallowRef<View>({x:0,y:0,z:1,depth:2})
const layer=computed(()=>levels[Math.round(view.value.depth)])
const links=computed(()=>edges(layer.value))
const reducedMotion=window.matchMedia('(prefers-reduced-motion: reduce)')
const low=0.006, high=2.7
const clamp=(value:number)=>Math.max(low,Math.min(high,value))
const selected=()=>props.selected ? layout.value.dots.get(props.selected) : undefined
let width=0, height=0, frame=0, moved=false
let motion:{from:View; to:View; start:number; duration:number}|undefined
function project(p:Position) {
  const {x,y,z}=view.value
  return {x:width/2+(p.x-x)*z,y:(height-44)/2+(p.y-y)*z}
}
function drawSoon() {
  if (!frame) frame=requestAnimationFrame(draw)
}
function travel(to:View,duration:number) {
  tracedArea=undefined
  hover()
  const from=view.value
  if (duration && !reducedMotion.matches &&
      (from.x!==to.x || from.y!==to.y || from.z!==to.z || from.depth!==to.depth)) {
    motion={from,to,start:performance.now(),duration}
  } else {
    motion=undefined
    view.value=to
  }
  drawSoon()
}
function advance(now:number) {
  if (!motion) return
  const {from,to,start,duration}=motion
  const elapsed=Math.max(0,now-start)
  if (elapsed>=duration || reducedMotion.matches) {
    view.value=to
    motion=undefined
    return
  }
  const t=1-(1-elapsed/duration)**3
  const z=from.z*(to.z/from.z)**t
  // Interpolate in inverse scale so the world point under the cursor stays
  // pinned throughout, not just at the beginning and end of a wheel gesture.
  const f=from.z===to.z ? t : (1/from.z-1/z)/(1/from.z-1/to.z)
  view.value={x:from.x+(to.x-from.x)*f,y:from.y+(to.y-from.y)*f,
    z,depth:from.depth+(to.depth-from.depth)*t}
  drawSoon()
}
watch(layer,level=>emit('level',level))

function overview() {
  const {dots,regions,groups}=layout.value
  if (dots.size===1 && regions.length===1 && regions[0].members.length===1 && !groups.length) {
    const {x,y}=dots.values().next().value!
    return {x,y,z:1.15}
  }
  let left=Infinity, right=-Infinity, top=Infinity, bottom=-Infinity
  for (const area of regions) {
    left=Math.min(left,area.left);right=Math.max(right,area.right)
    top=Math.min(top,area.top);bottom=Math.max(bottom,area.bottom)
  }
  for (const dot of dots.values()) {
    if (dot.region!==null) continue
    left=Math.min(left,dot.x-70);right=Math.max(right,dot.x+70)
    top=Math.min(top,dot.y-30);bottom=Math.max(bottom,dot.y+40)
  }
  const z=clamp(Math.min(1.15,(width-48)/(right-left+100),(height-134)/(bottom-top+90)))
  return {x:(left+right)/2,y:(top+bottom)/2-22/z,z}
}
function fit(animate=false) {
  if (!width || !height || !hasContent.value) return
  moved=false
  const full=overview()
  const depth=!layout.value.dots.size ? (layout.value.groups.length ? 1 : 0) : full.z<.23 ? 0 : full.z<.59 ? 1 : 2
  travel({...full,depth},animate?300:0)
}
function goTo(level:Layer, center?:Position|Area) {
  const {dots,regions,groups}=layout.value
  if (!hasContent.value) return
  moved=true
  const depth=levels.indexOf(level)
  const duration=Math.abs(view.value.depth-depth)>1 ? 420 : 300
  if (level==='region') {
    if (center && 'members' in center && !center.members.length) {
      const z=clamp(Math.min(.9,(width-56)/(center.right-center.left+120),(height-134)/(center.bottom-center.top+120)))
      return travel({x:center.x,y:center.y-22/z,z,depth},duration)
    }
    return travel({...overview(),depth},duration)
  }
  const focus=selected()
  if (level==='group') {
    const selectedRegion=props.selectedArea
      ? (regions.find(r=>r.id===props.selectedArea) ?? regions.find(r=>r.id===groups.find(g=>g.id===props.selectedArea)?.region))
      : undefined
    const area=center && 'members' in center ? center : selectedRegion ?? regions.find(r=>r.id===focus?.region)
    if (!area) return travel({...overview(),depth},duration)
    const z=clamp(Math.min(.8,(width-56)/(area.right-area.left),(height-134)/(area.bottom-area.top)))
    return travel({x:area.x,y:area.y-22/z,z,depth},duration)
  }
  let target=center ?? focus
  if (!target || 'members' in target) {
    const origin=target ?? view.value
    let best=Infinity
    let picked:Position|undefined
    for (const dot of dots.values()) {
      if (center && 'members' in center) {
        const inArea=center.id===center.region ? dot.region===center.id : dot.group===center.id
        if (!inArea) continue
      }
      const dist=(dot.x-origin.x)**2+(dot.y-origin.y)**2
      if (dist<best) { picked=dot;best=dist }
    }
    target=picked ?? (center && 'members' in center ? center : regions[0])
  }
  if (target) travel({x:target.x,y:target.y,z:level==='point'?1:1.75,depth},duration)
}
function zoom(factor:number,x=width/2,y=(height-44)/2) {
  if (!hasContent.value || factor===1) return
  const current=view.value
  // Do not queue notches. Reversing immediately abandons the previous target.
  const reverse=motion && (motion.to.z-current.z)*(factor-1)<0
  const base=motion && !reverse ? motion.to : current
  const z=clamp(base.z*factor)
  const delta=1/current.z-1/z
  let depth=Math.round(base.depth)
  // A small library can also be viewed as a single region at high scale.
  const fitted=overview().z
  const thresholds=[Math.min(.23,fitted*1.28),Math.min(.59,Math.max(.14,fitted*2.6)),1.45]
  if (factor>1 && z>=thresholds[depth]) depth++
  if (factor<1 && z<thresholds[depth-1]*.9) depth--
  moved=true
  travel({x:current.x+(x-width/2)*delta,y:current.y+(y-(height-44)/2)*delta,z,depth},reverse?100:155)
}
function wheel(event:WheelEvent) {
  const delta=event.deltaY*(event.deltaMode===1?16:event.deltaMode===2?height:1)
  zoom(Math.exp(-Math.min(180,Math.max(-180,delta))*.0015),event.offsetX,event.offsetY)
}
function reveal(id:string) {
  const dot=layout.value.dots.get(id)
  if (!dot) return
  const goal=motion?.to ?? view.value
  if (goal.depth<1.5) return goTo('point',dot)
  const {x,y}=project(dot)
  if (motion || x<88 || x>width-88 || y<70 || y>height-96) {
    moved=true
    travel({...goal,x:dot.x,y:dot.y},240)
  }
  drawSoon()
}
function emptyArea(id:string) {
  const {regions,groups}=layout.value
  const area=regions.find(a=>a.id===id) ?? groups.find(a=>a.id===id)
  if (area && !area.members.length) return area
}
defineExpose({reveal,emptyArea,showExcerpt:()=>goTo('excerpt')})

// The hit list contains only painted objects, in paint order. The all-links
// list also exposes intra-area citations and lines hidden by viewport clipping.
type Hit = Position & {w:number;h:number;title:string;id?:string;area?:Area;edge?:Connection;arrow?:Position}
let hits:Hit[]=[]
let hovered:Hit|undefined
let tracedArea:string|undefined
const font = '"Segoe UI","Microsoft YaHei UI",sans-serif'
// A pan changes positions but not the text metrics. Bound the cache to one zoom.
let labelScale=0
const pointLabels=new Map<string,{text:string;width:number}>()
function draw(now:number) {
  frame=0
  advance(now)
  const el=canvas.value, ctx=el?.getContext('2d')
  if (!el || !ctx || !width || !height) return
  const ratio=window.devicePixelRatio || 1
  if (el.width!==Math.round(width*ratio)) el.width=Math.round(width*ratio)
  if (el.height!==Math.round(height*ratio)) el.height=Math.round(height*ratio)
  ctx.setTransform(ratio,0,0,ratio,0,0)
  ctx.clearRect(0,0,width,height)
  ctx.textAlign='center'
  ctx.textBaseline='middle'
  const {depth}=view.value
  const dot=selected()
  for (const cloud of regions.value) {
    drawBackdrop(ctx,cloud,Math.max(.06,1-depth*.28-Math.max(0,depth-1)*.35),props.selectedArea ?? dot?.region ?? undefined)
  }
  if (depth>0) for (const cloud of groups.value) {
    drawBackdrop(ctx,cloud,Math.min(depth*.66,Math.max(.1,1.22-depth*.56)),props.selectedArea ?? dot?.group ?? undefined)
  }

  hits=[]
  const dominant=layer.value==='excerpt' ? 'point' : layer.value
  const weights=[Math.max(0,1-depth),Math.max(0,1-Math.abs(depth-1)),Math.min(1,Math.max(0,depth-1))]
  for (const [i,opacity] of weights.entries()) {
    if (opacity>.01 && levels[i]!==dominant) paintLayer(ctx,levels[i],opacity)
  }
  hits=paintLayer(ctx,dominant,weights[levels.indexOf(dominant)])
  ctx.resetTransform()
  el.dataset.level=layer.value
  el.dataset.count=String(layout.value.dots.size)
  el.dataset.matches=String(props.localCount)
  if (motion) el.dataset.transitioning='true'
  else delete el.dataset.transitioning
}

function drawBackdrop(ctx:CanvasRenderingContext2D,cloud:Cloud,opacity:number,active?:string) {
  const a=cloud.area
  const pos=project({x:(a.left+a.right)/2,y:(a.top+a.bottom)/2})
  const z=view.value.z
  const w=(a.right-a.left)*z,h=(a.bottom-a.top)*z
  if (pos.x+w/2<0 || pos.x-w/2>width || pos.y+h/2<0 || pos.y-h/2>height) return
  paintCloud(ctx,cloud,pos,z,opacity,(hovered?.id ?? active)===a.id)
}

function paintLayer(ctx:CanvasRenderingContext2D,level:Layer,opacity:number) {
  const {dots}=layout.value
  const {z,depth}=view.value
  const grouped=level==='region' || level==='group'
  const areas=level==='region'?layout.value.regions:layout.value.groups
  const selectedDot=selected()
  const edgesHere=edges(level)
  const crowded=grouped && edgesHere.length>9
  let context=grouped
    ? tracedArea ?? props.selectedArea ?? (level==='group' ? (selectedDot?.group ?? props.selected) : (selectedDot?.region ?? props.selected))
    : props.selected
  if (crowded && !context) {
    // The densest overview would otherwise be a mesh of crossing counts.
    // Keep a single starting neighbourhood until the pointer chooses another.
    let largest=0
    for (const area of areas) {
      const {x,y}=project(area)
      if (x<0 || x>width || y<0 || y>height || area.members.length<=largest) continue
      context=area.id
      largest=area.members.length
    }
  }
  const focus=hovered?.id ?? context
  const nearby=new Set<string>()
  const visible=(x:number,y:number,w:number,h:number)=>x+w>0 && x-w<width && y+h>0 && y-h<height
  const circle=(x:number,y:number,r:number,color:string)=>{
    ctx.fillStyle=color;ctx.beginPath();ctx.arc(x,y,r,0,2*Math.PI);ctx.fill()
  }
  const label=(text:string,pixels:number)=>{
    if (ctx.measureText(text).width<=pixels) return text
    const chars=Array.from(text)
    let lo=0,hi=chars.length
    while (lo+1<hi) {
      const mid=(lo+hi)>>1
      if (ctx.measureText(chars.slice(0,mid).join('')+'…').width>pixels) hi=mid
      else lo=mid
    }
    return chars.slice(0,lo).join('')+'…'
  }
  const centers=new Map<string,Position>()
  const directCenters=new Map<string,Position>()
  if (grouped) {
    for (const area of areas) centers.set(area.id,project(area))
    for (const [id,dot] of dots) {
      if (dot.group!==null || (level==='region' && dot.region!==null)) continue
      const pos=project(dot)
      if (visible(pos.x,pos.y,130,94)) {
        centers.set(id,pos)
        directCenters.set(id,pos)
      }
    }
  } else {
    const {x:cx,y:cy}=view.value
    for (const [id,dot] of dots) {
      const x=width/2+(dot.x-cx)*z
      if (x<=-130 || x>=width+130) continue
      const y=(height-44)/2+(dot.y-cy)*z
      if (y>-94 && y<height+94) centers.set(id,{x,y})
    }
  }
  const painted:Hit[]=[]
  // Reserve labels before placing badges. A crowded edge can still be
  // inspected through the complete citation list.
  const occupied:Position[]=[]
  if (grouped) for (const p of centers.values()) occupied.push(p)
  for (const edge of grouped ? edgesHere : visibleEdges(centers,focus)) {
    if (edge.from===edge.to) continue
    const active=edge.from===focus || edge.to===focus || hovered?.edge===edge
    if (active) {nearby.add(edge.from);nearby.add(edge.to)}
    // Hovering a direct point adds emphasis, not a new visibility filter.
    const inContext=grouped && (edge.from===context || edge.to===context)
    if (!active && !inContext && ((crowded && context) || centers.size>120)) continue
    const source=centers.get(edge.from),target=centers.get(edge.to)
    if (!source && !target || !active && !inContext && (!source || !target)) continue
    const a=source ?? project(dots.get(edge.from)!)
    const b=target ?? project(dots.get(edge.to)!)
    if (!visible((a.x+b.x)/2,(a.y+b.y)/2,Math.abs(a.x-b.x)/2+40,Math.abs(a.y-b.y)/2+40)) continue
    const dx=b.x-a.x,dy=b.y-a.y,len=Math.hypot(dx,dy)
    if (len<1) continue
    const bend=Math.min(grouped?36:22,len*0.12)
    const mx=(a.x+b.x)/2-dy/len*bend, my=(a.y+b.y)/2+dx/len*bend
    const color=active?'#ae402d':grouped?'#b65a42':'#56766d'
    ctx.globalAlpha=opacity*(active ? .9 : grouped ? .65 : .5)
    ctx.lineWidth=active?1.55:Math.min(1.9,1+Math.log2(edge.items.length)*0.18)
    ctx.strokeStyle=color
    const margin=grouped?Math.min(.34,Math.hypot(66*dx,38*dy)/(len*len)):0
    const inset=4*margin*(1-margin)*bend
    const control=2*bend-inset
    ctx.beginPath();ctx.moveTo(a.x+dx*margin-dy/len*inset,a.y+dy*margin+dx/len*inset)
    ctx.quadraticCurveTo((a.x+b.x)/2-dy/len*control,(a.y+b.y)/2+dx/len*control,
      b.x-dx*margin-dy/len*inset,b.y-dy*margin+dx/len*inset)
    ctx.stroke()
    if (len<55) continue
    const count=edge.items.length
    const badge=count>1 || grouped
    let x=mx,y=my,at=.5
    if (badge || !visible(mx,my,20,20)) {
      let room=false
      for (const fraction of [0.5,0.35,0.65,0.23,0.77,0.12,0.88,0.06,0.94]) {
        if (fraction<=margin || fraction>=1-margin) continue
        const curve=4*fraction*(1-fraction)*bend
        x=a.x+dx*fraction-dy/len*curve
        y=a.y+dy*fraction+dx/len*curve
        if (x<25 || y<22 || x>width-25 || y>height-22) continue
        if (painted.some(p=>Math.abs(p.x-x)<40 && Math.abs(p.y-y)<25)) continue
        if (occupied.some(p=>Math.abs(p.x-x)<Math.min(86,len*.46) && Math.abs(p.y-y)<36)) continue
        at=fraction
        room=true
        break
      }
      if (!room) continue
    }
    const slope=4*bend*(1-2*at)/len
    const angle=Math.atan2(dy+dx*slope,dx-dy*slope)
    const arrow=badge ? {x:x+17*Math.cos(angle),y:y+17*Math.sin(angle)} : {x,y}
    ctx.save();ctx.translate(arrow.x,arrow.y);ctx.rotate(angle)
    ctx.fillStyle=color;ctx.beginPath();ctx.moveTo(6,0);ctx.lineTo(-4,5);ctx.lineTo(-4,-5);ctx.fill()
    ctx.restore()
    painted.push({x,y,w:17,h:14,edge,arrow,title:edge.fromName+' → '+edge.toName+' · '+count+' 处引用'})
  }
  // Draw counts after all curves, so crossing edges never strike through text.
  ctx.globalAlpha=opacity
  for (const {x,y,edge} of painted) {
    if (!edge || (edge.items.length===1 && !grouped)) continue
    const active=edge.from===focus || edge.to===focus || hovered?.edge===edge
    ctx.font='600 12px '+font
    ctx.lineWidth=6;ctx.lineJoin='round';ctx.strokeStyle='#fffdf6'
    ctx.strokeText(String(edge.items.length),x,y,28)
    ctx.fillStyle=active?'#933728':'#824436'
    ctx.fillText(String(edge.items.length),x,y,28)
  }
  if (grouped) {
    const summaries=level==='region'?regionLabels.value:groupLabels.value
    for (const {area,matches} of summaries) {
      const {x,y}=centers.get(area.id)!
      if (!visible(x,y,94,50)) continue
      const active=area.id===focus
      const w=Math.min(180,Math.max(24,(area.right-area.left)*z-8))
      const h=(area.bottom-area.top)*z
      ctx.globalAlpha=opacity*(props.matches && !matches && !active ? .55 : 1)
      const empty=!area.members.length
      const areaTip=area.name+(empty?' · 空岛，点击查看页面':' · 点击展开')
      if (w<40 || h<26) {
        circle(x,y,active?6:4,matches?'#ce8b13':active?'#126650':empty?'#8ba49b':'#608674')
        painted.push({x,y,w:10,h:10,title:areaTip,area,id:area.id})
        continue
      }
      const large=level==='region' && w>100 && h>64
      const count=h>45 && w>=70
      const line=y-(count?9:0)
      ctx.font=large?'bold 23px "Songti SC","SimSun",serif':'600 '+(w<86?12:15)+'px '+font
      const title=label(area.name,w)
      ctx.lineJoin='round';ctx.lineWidth=4
      ctx.strokeStyle='#faf8f0b3'
      ctx.strokeText(title,x,line)
      ctx.fillStyle=active?'#075e51':empty?'#4a6861':'#1a3935'
      ctx.fillText(title,x,line)
      if (count) {
        const summary=matches?matches+' 命中':empty?'0 个知识点':area.members.length+' 个知识点'
        ctx.font='12px '+font
        ctx.strokeText(summary,x,y+14,w)
        ctx.fillStyle=matches?'#904e02':empty?'#5e7b74':'#34554d'
        ctx.fillText(summary,x,y+14,w)
      }
      if (matches || active) {
        ctx.fillStyle=matches?'#cb8815':'#177668'
        ctx.fillRect(x-Math.min(18,w*.3),line-(large?20:14),Math.min(36,w*.6),2)
      }
      painted.push({x,y,w:w/2,h:count?26:14,title:areaTip,area,id:area.id})
    }
    if (directCenters.size) {
      for (const [id,pos] of directCenters) {
        const {point}=dots.get(id)!
        const {x,y}=pos, match=props.matches?.has(id), active=id===focus || id===props.selected
        ctx.globalAlpha=opacity*(active || match ? 1 : props.matches || (focus && !nearby.has(id)) ? .72 : .94)
        const color=isLit(point)?'#1f5da3':'#576166'
        const radius=Math.max(3.5,Math.min(7.5,z*7))+(active?1.5:0)
        if (match) circle(x,y,radius+8,'#f4d277')
        if (active) {circle(x,y,radius+5,'#699a95');circle(x,y,radius+3.5,'#f6f9f6')}
        circle(x,y,radius+1.3,'white');circle(x,y,radius,color)
        if (!isLit(point)) circle(x,y,radius*.68,'#fffefa')
        if (z>=.32 || active) {
          ctx.font=(active?'600 ':'500 ')+Math.max(11,Math.min(14,13*z+2))+'px '+font
          const text=label(point.name,Math.min(156,Math.max(72,z*130)))
          const tw=ctx.measureText(text).width
          ctx.lineWidth=3.5;ctx.lineJoin='round';ctx.strokeStyle='#fafaf4'
          ctx.strokeText(text,x,y+radius+14);ctx.fillStyle=active?'#134e84':'#243f3d'
          ctx.fillText(text,x,y+radius+14)
          painted.push({id,x,y:y+8,w:Math.max(16,tw/2+4),h:26,title:point.name})
        } else {
          painted.push({id,x,y,w:radius+5,h:radius+5,title:point.name})
        }
      }
    }
  } else {
    if (labelScale!==z) {labelScale=z;pointLabels.clear()}
    const drawPoint=(id:string,pos:Position)=>{
      const {point}=dots.get(id)!
      const {x,y}=pos, match=props.matches?.has(id), active=id===focus || id===props.selected
      ctx.globalAlpha=opacity*(active || match ? 1 : props.matches || (focus && !nearby.has(id)) ? .74 : 1)
      const color=isLit(point)?'#1f5da3':'#576166'
      const radius=Math.max(3,Math.min(9,z*8))+(active?2:0)
      if (match) circle(x,y,radius+9,'#f4d277')
      if (active) {circle(x,y,radius+6,'#699a95');circle(x,y,radius+4,'#f6f9f6')}
      circle(x,y,radius+1.5,'white');circle(x,y,radius,color)
      if (!isLit(point)) circle(x,y,radius*.7,'#fffefa')
      if (z<.48 && !active) {
        painted.push({id,x,y,w:radius+4,h:radius+4,title:point.name})
        return
      }
      ctx.font=(active?'600 ':'500 ')+Math.max(12,Math.min(16,14*z))+'px '+font
      let metrics=active?undefined:pointLabels.get(id)
      if (!metrics) {
        const text=label(point.name,Math.min(184,z*126))
        metrics={text,width:ctx.measureText(text).width}
        if (!active) pointLabels.set(id,metrics)
      }
      const {text}=metrics
      ctx.lineWidth=4;ctx.lineJoin='round';ctx.strokeStyle='#fafaf4'
      ctx.strokeText(text,x,y+radius+16);ctx.fillStyle=active?'#134e84':'#243f3d'
      ctx.fillText(text,x,y+radius+16)
      painted.push({id,x,y:y+10,w:Math.max(18,metrics.width/2+4),h:30,title:point.name})
    }
    for (const [id,pos] of centers) if (id!==focus && id!==props.selected) drawPoint(id,pos)
    if (props.selected && props.selected!==focus && centers.has(props.selected)) drawPoint(props.selected,centers.get(props.selected)!)
    if (focus && centers.has(focus)) drawPoint(focus,centers.get(focus)!)

    if (depth>2 && selectedDot && props.excerpt!==undefined) {
      const {x,y}=project(selectedDot)
      if (visible(x,y,0,0)) {
        const t=depth-2, w=Math.min(300,width-24)
        const left=Math.max(12,Math.min(width-12-w,x-w/2))
        const top=y>178 ? y-132 : y+46
        const {point}=selectedDot
        const detail=props.excerpt || (isLit(point) ? '核对摘录中…'
          : point.description ? point.description : '尚未绑定可读原文')
        ctx.save()
        ctx.translate(x,y);ctx.scale(.83+.17*t,.83+.17*t);ctx.translate(-x,-y)
        ctx.globalAlpha=t
        ctx.shadowColor='#143e3825';ctx.shadowBlur=20;ctx.shadowOffsetY=5
        ctx.lineWidth=1
        ctx.fillStyle='#fffefa';ctx.strokeStyle='#d5dccf'
        ctx.beginPath();ctx.roundRect(left,top,w,108,9);ctx.fill();ctx.stroke()
        ctx.shadowColor='transparent'
        ctx.textAlign='left'
        ctx.fillStyle='#ae402d';ctx.fillRect(left+15,top+16,3,15)
        ctx.font='600 15px '+font;ctx.fillStyle='#183832'
        ctx.fillText(label(point.name,w-48),left+27,top+24)
        ctx.font='14px '+font;ctx.fillStyle='#344b47'
        const line=detail.replace(/\s+/g,' ').trim()
        const first=label(line,w-32)
        const split=first===line?line.length:first.length-1
        ctx.fillText(line.slice(0,split),left+16,top+54)
        ctx.fillText(label(line.slice(split),w-32),left+16,top+80)
        ctx.restore()
        if (t>=.5) painted.push({x:left+w/2,y:top+54,w:w/2,h:54,id:point.id,title:point.name})
      }
    }
  }
  ctx.globalAlpha=1
  return painted
}

let drag:{pointer:number; x:number; y:number; cx:number; cy:number; panning:boolean}|undefined
function hit(event:PointerEvent) {
  for(let i=hits.length-1;i>=0;i--) {
    const item=hits[i]
    if (Math.abs(event.offsetX-item.x)<=item.w && Math.abs(event.offsetY-item.y)<=item.h) return item
    if (item.arrow && Math.hypot(event.offsetX-item.arrow.x,event.offsetY-item.arrow.y)<=11) return item
  }
  // Give text and citation badges first refusal, then the island itself.
  const ctx=canvas.value!.getContext('2d')!
  const {x,y,z}=view.value
  const px=x+(event.offsetX-width/2)/z, py=y+(event.offsetY-(height-44)/2)/z
  const candidates=layer.value==='region'
    ? regions.value
    : layer.value==='group'
      ? [...groups.value,...regions.value.filter(c=>!c.area.members.length)]
      : [...groups.value.filter(c=>!c.area.members.length),...regions.value.filter(c=>!c.area.members.length)]
  for (const {area,outline} of candidates) {
    if (px<area.left || px>area.right || py<area.top || py>area.bottom) continue
    if (ctx.isPointInPath(outline,px-(area.left+area.right)/2,py-(area.top+area.bottom)/2)) {
      return hits.find(h=>h.area===area) ?? {
        x:event.offsetX,y:event.offsetY,w:0,h:0,
        title:area.name+(!area.members.length?' · 空岛，点击选中或新建知识点':' · 点击展开'),area,id:area.id,
      }
    }
  }
}
function hover(item?:Hit) {
  if (hovered?.id===item?.id && hovered?.edge===item?.edge) return
  hovered=item
  if (canvas.value) {
    canvas.value.title=item?.title ?? ''
    canvas.value.style.cursor=item?'pointer':''
  }
  drawSoon()
}
function down(event:PointerEvent) {
  if (event.button!==0 || !event.isPrimary) return
  canvas.value!.setPointerCapture(event.pointerId)
  if (motion) {
    motion=undefined
    view.value={...view.value,depth:Math.round(view.value.depth)}
    drawSoon()
  }
  drag={pointer:event.pointerId,x:event.clientX,y:event.clientY,cx:view.value.x,cy:view.value.y,panning:false}
}
function move(event:PointerEvent) {
  if (!drag) {
    if (motion) return
    const item=hit(event)
    if (item?.area) tracedArea=item.id
    return hover(item)
  }
  if (event.pointerId!==drag.pointer) return
  const dx=event.clientX-drag.x,dy=event.clientY-drag.y
  if (!drag.panning && Math.hypot(dx,dy)<4) return
  moved=drag.panning=true
  tracedArea=undefined
  hover()
  view.value={...view.value,x:drag.cx-dx/view.value.z,y:drag.cy-dy/view.value.z}
  drawSoon()
}
function up(event:PointerEvent) {
  if (!drag || event.pointerId!==drag.pointer) return
  const item=hit(event)
  if (!drag.panning && item) {
    if (item.edge) emit('trace',[item.edge])
    else if (item.area) {
      const area=item.area
      const hasChildren=layout.value.groups.some(g=>g.region===area.id)
      if (!area.members.length) {
        emit('selectArea',area.id)
        if (layer.value==='region' && hasChildren) goTo('group',area)
        else goTo(layer.value==='region'?'region':'group',area)
      } else {
        emit('selectArea')
        if (layer.value==='region') goTo(hasChildren?'group':'point',area)
        else goTo('point',area)
      }
    }
    else if (item.id) emit('select',item.id)
  }
  drag=undefined
}
function clearHover() {
  tracedArea=undefined
  hover()
  drawSoon()
}
function cancel() {drag=undefined;clearHover()}

watch([()=>props.points,props.tree.notes],()=>{
  pointLabels.clear()
  const hadFocus=!!selected()
  tracedArea=undefined
  layout.value=layoutPoints(props.points,props.tree,layout.value)
  hover()
  if (!hasContent.value) { moved=false;motion=undefined }
  if (!moved) fit()
  if (!hadFocus && props.selected && width && height) reveal(props.selected)
  drawSoon()
},{immediate:true})
watch([()=>props.matches,()=>props.excerpt,()=>props.selectedArea],drawSoon)
watch(()=>props.selected,id=>{
  tracedArea=undefined
  if (id && width && height) reveal(id)
  drawSoon()
})
const observer=new ResizeObserver(([entry])=>{
  if (!entry.contentRect.width || !entry.contentRect.height) return
  const first=!width
  const narrower=entry.contentRect.width<width
  width=entry.contentRect.width; height=entry.contentRect.height
  if (!moved) fit()
  if (props.selected && (first || (narrower && view.value.depth>=1.5))) reveal(props.selected)
  drawSoon()
})
onMounted(()=>observer.observe(canvas.value!))
onUnmounted(()=>{observer.disconnect();cancelAnimationFrame(frame)})
</script>

<template>
  <div class="point-map">
    <canvas ref="canvas" aria-label="知识点引用图" @wheel.prevent="wheel"
      @pointerdown="down" @pointermove="move" @pointerup="up" @pointerleave="clearHover()"
      @pointercancel="cancel" @lostpointercapture="cancel"/>
    <div v-if="hasContent" class="levels" role="group" aria-label="云图层级">
      <button v-for="(name,key) in layers" :key="key" :aria-pressed="layer===key" @click="goTo(key)">{{ name }}</button>
    </div>
    <button v-if="links.length" class="trace" @click="emit('trace',links)"><ListTree/>引用清单</button>
    <span v-if="layer==='excerpt' && !props.selected && points.length" class="hint">点选知识点查看摘录</span>
    <div class="legend"><i/>亮点<i/>灰点</div>
    <div class="zoom">
      <button aria-label="缩小云图" :disabled="view.z<=low" @click="zoom(0.8)"><Minus/></button>
      <span>{{ Math.round(view.z*100) }}%</span>
      <button aria-label="放大云图" :disabled="view.z>=high" @click="zoom(1.25)"><Plus/></button>
      <button aria-label="适应画布" title="适应画布" @click="fit(true)"><Maximize/></button>
    </div>
  </div>
</template>

<style scoped>
.point-map {
  position:relative; min-width:0; min-height:0; width:100%; height:100%; overflow:hidden;
  background:#f7f5ee; container-type:inline-size;
}
.hint { position:absolute; bottom:64px; left:50%; transform:translateX(-50%); color:#36564f;
  padding:6px 12px; white-space:nowrap; border-radius:8px; background:#fffefa; pointer-events:none }
canvas { display:block; width:100%; height:100%; cursor:grab; touch-action:none }
canvas:active { cursor:grabbing }
.legend,.zoom,.levels,.trace { position:absolute; display:flex; align-items:center; font-size:12px; color:var(--muted) }
.legend { left:16px; bottom:22px; gap:6px; pointer-events:none }
i { width:10px; height:10px; border-radius:50%; background:#1f5da3 }
i+i { margin-left:8px; border:2px solid #576166; background:#fffefa }
.zoom,.levels,.trace { background:var(--mc-paper,white); border:1px solid var(--line); border-radius:9px; padding:3px; box-shadow:0 2px 6px #183e3710 }
.zoom { bottom:14px; right:16px }
.zoom button { width:30px; height:30px; padding:0; color:var(--ink) }
.zoom button:last-child { border-left:1px solid var(--line); border-radius:0 6px 6px 0; margin-left:2px }
.zoom span { min-width:42px; text-align:center; font-variant-numeric:tabular-nums }
.levels { top:14px; left:14px }
.levels button { height:28px; color:var(--ink); font-size:13px }
.levels button[aria-pressed=true] { background:#e0eee6; color:#136456; font-weight:550 }
.trace { top:14px; right:14px; padding:0 10px; color:var(--mc-accent,#3d5b8a) }
@container(max-width:415px) { .trace { top:57px } }
</style>
