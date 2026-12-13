<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef, watch } from 'vue'
import { ListTree, Maximize, Minus, Plus } from '@lucide/vue'
import { layoutPoints, type Area, type Layout, type Position } from './mapLayout'
import { connections, type Connection, type Layer } from './citations'
import type { KnowledgePoint } from './points'
import type { PageTreeState } from './tree'

const props = defineProps<{
  points:readonly KnowledgePoint[]
  selected?:string
  matches:ReadonlySet<string>|null
  tree:PageTreeState
  excerpt:string
  localCount:number
}>()
const emit = defineEmits<{
  select:[id:string]
  level:[layer:Layer]
  trace:[edges:Connection[]]
}>()
const layers = {region:'领域',group:'子领域',point:'知识点',excerpt:'原文'}
const layer = ref<Layer>('point')
const scale = ref(1)
const canvas = ref<HTMLCanvasElement>()
const layout = shallowRef<Layout>({dots:new Map(),regions:[],groups:[]})
const grouped = computed(()=>layer.value==='region' || layer.value==='group')
const areas = computed(()=>layer.value==='region' ? layout.value.regions : layout.value.groups)
const links = computed(()=>connections(layout.value,grouped.value ? layer.value : 'point'))
const palette = [
  ['#426ed0','#eef4ff'],['#15857e','#e8f8f5'],['#8657c3','#f5efff'],
  ['#b56c25','#fff5e7'],['#467d9d','#eaf6fc'],['#b35b7d','#fef0f5'],
]
const colors = new Map<string,string[]>()
const summaries = computed(()=>areas.value.map(area=>{
  let lit=0, matches=0
  for (const id of area.members) {
    if (layout.value.dots.get(id)?.point.lit) lit++
    if (props.matches?.has(id)) matches++
  }
  return {area,lit,matches}
}))

let width=0, height=0, cx=0, cy=0, frame=0, moved=false
const low=0.006, high=2.7
const clamp=(value:number)=>Math.max(low,Math.min(high,value))
const project=(p:Position)=>({x:width/2+(p.x-cx)*scale.value, y:(height-44)/2+(p.y-cy)*scale.value})
const selected=()=>props.selected ? layout.value.dots.get(props.selected) : undefined
function drawSoon() {
  if (!frame) frame=requestAnimationFrame(draw)
}

function setLayer(value:Layer) {
  if (value===layer.value) return
  layer.value=value
  emit('level',value)
  hover()
}
function centerBounds() {
  let left=Infinity, right=-Infinity, top=Infinity, bottom=-Infinity
  for (const {x,y} of layout.value.dots.values()) {
    left=Math.min(left,x); right=Math.max(right,x)
    top=Math.min(top,y); bottom=Math.max(bottom,y)
  }
  if (layout.value.dots.size>1) {
    for (const area of layout.value.regions) {
      left=Math.min(left,area.left);right=Math.max(right,area.right)
      top=Math.min(top,area.top);bottom=Math.max(bottom,area.bottom)
    }
  }
  cx=(left+right)/2; cy=(top+bottom)/2
  const z=clamp(Math.min(1.15,(width-48)/(right-left+100),(height-134)/(bottom-top+90)))
  if (layout.value.dots.size>1) cy-=22/z
  return z
}
function fit() {
  if (!width || !height || !layout.value.dots.size) return
  moved=false
  scale.value=centerBounds()
  setLayer(scale.value<0.23 ? 'region' : scale.value<0.59 ? 'group' : 'point')
  drawSoon()
}

function goTo(level:Layer, center?:Position|Area) {
  if (!layout.value.dots.size) return
  const focus=center ?? selected()
  moved=true
  setLayer(level)
  if (level==='region' || (level==='group' && !center)) scale.value=centerBounds()
  else if (level==='group' && center && 'members' in center) {
    const area=center
    scale.value=clamp(Math.min(0.8,(width-56)/(area.right-area.left),(height-134)/(area.bottom-area.top)))
    cx=(area.left+area.right)/2; cy=(area.top+area.bottom)/2-22/scale.value
  } else {
    scale.value=level==='point' ? 1 : 1.75
    let target=focus
    if (!target || 'members' in target) {
      const origin=target ?? {x:cx,y:cy}
      let best=Infinity
      for (const dot of layout.value.dots.values()) {
        const dist=(dot.x-origin.x)**2+(dot.y-origin.y)**2
        if (center && 'members' in center && dot.group!==center.id) continue
        if (dist<best) { target=dot;best=dist }
      }
    }
    if (target) {cx=target.x;cy=target.y}
  }
  drawSoon()
}
function zoom(factor:number,x=width/2,y=(height-44)/2) {
  const next=clamp(scale.value*factor)
  const delta=1/scale.value-1/next
  cx+=(x-width/2)*delta; cy+=(y-(height-44)/2)*delta
  moved=true
  scale.value=next
  // Let a small library occupy the full canvas even at the overview level.
  if (factor>1) {
    if (layer.value==='region' && next>=0.23) setLayer('group')
    else if (layer.value==='group' && next>=0.59) setLayer('point')
    else if (layer.value==='point' && next>=1.45) setLayer('excerpt')
  } else {
    if (layer.value==='excerpt' && next<1.45) setLayer('point')
    else if (layer.value==='point' && next<0.59) setLayer('group')
    else if (layer.value==='group' && next<0.23) setLayer('region')
  }
  drawSoon()
}
function wheel(event:WheelEvent) {
  zoom(event.deltaY>0 ? 1/1.16 : 1.16,event.offsetX,event.offsetY)
}
function reveal(id:string) {
  const dot=layout.value.dots.get(id)
  if (!dot) return
  if (grouped.value) goTo('point',dot)
  else {
    const {x,y}=project(dot)
    if (x<88 || x>width-88 || y<70 || y>height-96) {
      cx=dot.x; cy=dot.y; moved=true
    }
    drawSoon()
  }
}
defineExpose({reveal,showExcerpt:()=>goTo('excerpt')})

// The hit list contains only painted objects, in paint order. The all-links
// list also exposes intra-area citations and lines hidden by viewport clipping.
type Hit = Position & {w:number;h:number;title:string;id?:string;area?:Area;edge?:Connection}
let hits:Hit[]=[]
let hovered:Hit|undefined
const font = '"Segoe UI","Microsoft YaHei UI",sans-serif'
function draw() {
  frame=0
  const el=canvas.value, ctx=el?.getContext('2d')
  if (!el || !ctx || !width || !height) return
  const ratio=window.devicePixelRatio || 1
  if (el.width!==Math.round(width*ratio)) el.width=Math.round(width*ratio)
  if (el.height!==Math.round(height*ratio)) el.height=Math.round(height*ratio)
  ctx.setTransform(ratio,0,0,ratio,0,0)
  ctx.clearRect(0,0,width,height)
  ctx.textAlign='center'
  ctx.textBaseline='middle'
  const z=scale.value
  const {dots,regions,groups}=layout.value
  const selectedDot=selected()
  const selectedKey=layer.value==='region' ? selectedDot?.region : layer.value==='group' ? selectedDot?.group : props.selected
  const focus=hovered?.id ?? selectedKey
  const nearby=new Set<string>()
  const visible=(x:number,y:number,w:number,h:number)=>x+w>0 && x-w<width && y+h>0 && y-h<height
  const rect=(x:number,y:number,w:number,h:number,color:string,border:string,radius=12)=>{
    ctx.fillStyle=color;ctx.strokeStyle=border
    ctx.beginPath();ctx.roundRect(x,y,w,h,radius);ctx.fill();ctx.stroke()
  }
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
  const backdrop=(area:Area,sub:boolean)=>{
    const {x,y}=project({x:area.left,y:area.top})
    const w=(area.right-area.left)*z,h=(area.bottom-area.top)*z
    if (!visible(x+w/2,y+h/2,w/2,h/2)) return
    const [color,wash]=colors.get(area.region)!
    ctx.lineWidth=1
    rect(x,y,w,h,sub?'#ffffffab':wash+'c4',color+(sub?'30':'55'),Math.min(20,w/5,h/5))
    if (w>100 && (!sub || area.id!==('@'+area.region)) && (sub ? z>0.64 : z>0.32) && layer.value!=='region') {
      ctx.fillStyle=color;ctx.textAlign='left'
      ctx.font=(sub?'500 12px ':'600 14px ')+font
      ctx.fillText(label(area.name,w-28),x+14,y+Math.min(sub?18:23,(sub?20:28)*z))
      ctx.textAlign='center'
    }
  }
  for (const area of regions) backdrop(area,false)
  if (!grouped.value) for (const area of groups) backdrop(area,true)

  hits=[]
  const centers=new Map<string,Position>()
  if (grouped.value) {
    for (const area of areas.value) centers.set(area.id,project(area))
  } else {
    for (const [id,dot] of dots) {
      const p=project(dot)
      if (visible(p.x,p.y,130,94)) centers.set(id,p)
    }
  }
  const edgeHits:Hit[]=[]
  // Reserve labels before placing badges. A crowded edge can still be
  // inspected through the complete citation list.
  const occupied:Position[]=[]
  if (grouped.value) for (const p of centers.values()) occupied.push(p)
  for (const edge of links.value) {
    if (edge.from===edge.to) continue
    const active=edge.from===focus || edge.to===focus || hovered?.edge===edge
    if (active) {nearby.add(edge.from);nearby.add(edge.to)}
    if (!centers.has(edge.from) && !centers.has(edge.to)) continue
    const a=centers.get(edge.from) ?? project(dots.get(edge.from)!)
    const b=centers.get(edge.to) ?? project(dots.get(edge.to)!)
    if (!visible((a.x+b.x)/2,(a.y+b.y)/2,Math.abs(a.x-b.x)/2+40,Math.abs(a.y-b.y)/2+40)) continue
    const dx=b.x-a.x,dy=b.y-a.y,len=Math.hypot(dx,dy)
    if (len<1) continue
    const bend=Math.min(grouped.value?36:22,len*0.12)
    const mx=(a.x+b.x)/2-dy/len*bend, my=(a.y+b.y)/2+dx/len*bend
    const color=active?'#326ede':'#8da7ce'
    ctx.globalAlpha=active?1:focus?0.23:0.68
    ctx.lineWidth=active?2.2:Math.min(3,1+Math.log2(edge.items.length)*0.32)
    ctx.strokeStyle=color
    ctx.beginPath();ctx.moveTo(a.x,a.y)
    ctx.quadraticCurveTo(2*mx-(a.x+b.x)/2,2*my-(a.y+b.y)/2,b.x,b.y)
    ctx.stroke()
    if (len<55 || !visible(mx,my,20,20)) continue
    const count=edge.items.length
    const badge=count>1 || grouped.value
    let x=mx,y=my
    if (badge) {
      let room=false
      for (const fraction of [0.5,0.35,0.65,0.23,0.77]) {
        const curve=4*fraction*(1-fraction)*bend
        x=a.x+dx*fraction-dy/len*curve
        y=a.y+dy*fraction+dx/len*curve
        if (edgeHits.some(p=>Math.abs(p.x-x)<40 && Math.abs(p.y-y)<25)) continue
        if (occupied.some(p=>Math.abs(p.x-x)<105 && Math.abs(p.y-y)<47)) continue
        room=true
        break
      }
      if (!room) continue
    }
    ctx.save();ctx.translate(x,y);ctx.rotate(Math.atan2(dy,dx))
    if (badge) ctx.translate(21,0)
    ctx.fillStyle=color;ctx.beginPath();ctx.moveTo(6,0);ctx.lineTo(-4,5);ctx.lineTo(-4,-5);ctx.fill()
    ctx.restore()
    edgeHits.push({x,y,w:20,h:16,edge,title:edge.fromName+' → '+edge.toName+' · '+count+' 处引用'})
  }
  // Draw counts after all curves, so crossing edges never strike through text.
  ctx.globalAlpha=1
  for (const {x,y,edge} of edgeHits) {
    if (!edge || (edge.items.length===1 && !grouped.value)) continue
    const active=edge.from===focus || edge.to===focus || hovered?.edge===edge
    ctx.lineWidth=1
    rect(x-17,y-10,34,20,'white',active?'#326ede':'#9eb2d2',10)
    ctx.fillStyle=active?'#245bc7':'#43577c';ctx.font='600 11px '+font
    ctx.fillText(String(edge.items.length),x,y,28)
  }
  hits=edgeHits
  if (grouped.value) {
    for (const {area,lit,matches} of summaries.value) {
      const {x,y}=centers.get(area.id)!
      if (!visible(x,y,94,50)) continue
      const [color]=colors.get(area.region)!
      const active=area.id===focus
      const w=Math.min(170,Math.max(56,(area.right-area.left)*z-10))
      const h=Math.min(68,Math.max(38,(area.bottom-area.top)*z-8))
      ctx.globalAlpha=props.matches && !matches && !active ? 0.56 : 1
      ctx.lineWidth=active||matches?2:1
      rect(x-w/2,y-h/2,w,h,matches?'#fffae8':'#ffffff',matches?'#e7ab37':active?color:color+'86')
      ctx.font='600 '+(w<96?'12px ':'15px ')+font;ctx.fillStyle=color
      ctx.fillText(label(area.name,w-12),x,y-9)
      ctx.font='12px '+font;ctx.fillStyle='#526582'
      ctx.fillText(matches?matches+' 命中':w<112?String(area.members.length):area.members.length+' 点  ·  '+lit+' 已点亮',x,y+10,w-10)
      hits.push({x,y,w:w/2,h:h/2,title:area.name+' · 点击展开',area,id:area.id})
    }
  } else {
    const drawPoint=(id:string,pos:Position)=>{
      const {point}=dots.get(id)!
      const {x,y}=pos, match=props.matches?.has(id), active=id===focus || id===props.selected
      const lit=point.lit
      ctx.globalAlpha=active || match ? 1 : props.matches || (focus && !nearby.has(id)) ? 0.46 : 1
      const color=lit?'#2861d9':'#94a0b5'
      if (layer.value==='excerpt') {
        const w=Math.min(240,160*z)
        ctx.lineWidth=active?2:1
        rect(x-w/2,y-48,w,96,match?'#fff9df':'white',active?'#477be2':'#c3d2eb')
        ctx.fillStyle='#24395c';ctx.font='600 15px '+font
        ctx.fillText(label(point.name,w-22),x,y-27)
        const source=point.bindings.find(b=>b.state==='ok')
        const detail=id===props.selected && props.excerpt ? props.excerpt :
          point.question || source?.title || '尚未绑定原文'
        ctx.font='13px '+font;ctx.fillStyle='#596d8c'
        ctx.fillText(label(detail.replace(/\s+/g,' '),w-20),x,y+1)
        ctx.fillStyle=lit?'#2861d9':'#72819a';ctx.font='12px '+font
        ctx.fillText((lit?'亮点':'灰点')+'  ·  '+(source?'点击回读':'查看线索'),x,y+27)
        hits.push({x,y,w:w/2,h:48,id,title:point.name})
        return
      }
      const radius=Math.max(6,Math.min(13,z*11))+(active?2:0)
      if (match) circle(x,y,radius+9,'#f6d673')
      if (active) {circle(x,y,radius+6,'#7299ed');circle(x,y,radius+4,'#eef4ff')}
      circle(x,y,radius+2,'white');circle(x,y,radius,color)
      circle(x,y,radius*(lit?0.31:0.72),lit?'white':'#f3f6fa')
      ctx.font=(active?'600 ':'500 ')+Math.max(12,Math.min(16,14*z))+'px '+font
      const text=label(point.name,Math.min(180,z*135))
      ctx.lineWidth=5;ctx.lineJoin='round';ctx.strokeStyle='#fbfcff'
      ctx.strokeText(text,x,y+radius+17);ctx.fillStyle=active?'#245ac7':'#344560'
      ctx.fillText(text,x,y+radius+17)
      hits.push({id,x,y:y+10,w:Math.max(18,ctx.measureText(text).width/2+4),h:30,title:point.name})
    }
    for (const [id,pos] of centers) if (id!==focus) drawPoint(id,pos)
    if (focus && centers.has(focus)) drawPoint(focus,centers.get(focus)!)
  }
  ctx.globalAlpha=1
  el.dataset.level=layer.value
  el.dataset.count=String(dots.size)
  el.dataset.matches=String(props.localCount)
}

let drag:{pointer:number; x:number; y:number; cx:number; cy:number; panning:boolean}|undefined
function hit(event:PointerEvent) {
  for(let i=hits.length-1;i>=0;i--) {
    const item=hits[i]
    if (Math.abs(event.offsetX-item.x)<=item.w && Math.abs(event.offsetY-item.y)<=item.h) return item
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
  drag={pointer:event.pointerId,x:event.clientX,y:event.clientY,cx,cy,panning:false}
}
function move(event:PointerEvent) {
  if (!drag) return hover(hit(event))
  if (event.pointerId!==drag.pointer) return
  const dx=event.clientX-drag.x,dy=event.clientY-drag.y
  if (!drag.panning && Math.hypot(dx,dy)<4) return
  moved=drag.panning=true
  hover()
  cx=drag.cx-dx/scale.value; cy=drag.cy-dy/scale.value
  drawSoon()
}
function up(event:PointerEvent) {
  if (!drag || event.pointerId!==drag.pointer) return
  const item=hit(event)
  if (!drag.panning && item) {
    if (item.edge) emit('trace',[item.edge])
    else if (item.area) goTo(layer.value==='region'?'group':'point',item.area)
    else if (item.id) emit('select',item.id)
  }
  drag=undefined
}
function cancel() {drag=undefined;hover()}

watch([()=>props.points,props.tree.notes],()=>{
  const hadFocus=!!selected()
  layout.value=layoutPoints(props.points,props.tree,layout.value)
  for (const {id} of layout.value.regions) {
    if (!colors.has(id)) colors.set(id,palette[colors.size%palette.length])
  }
  hover()
  if (!layout.value.dots.size) moved=false
  if (!moved) fit()
  if (!hadFocus && props.selected && width && height) reveal(props.selected)
  drawSoon()
},{immediate:true})
watch([()=>props.matches,()=>props.excerpt],drawSoon)
watch(()=>props.selected,id=>{
  if (id && width && height) reveal(id)
  drawSoon()
})
const observer=new ResizeObserver(([entry])=>{
  if (!entry.contentRect.width || !entry.contentRect.height) return
  const first=!width
  const narrower=entry.contentRect.width<width
  width=entry.contentRect.width; height=entry.contentRect.height
  if (!moved) fit()
  if (props.selected && (first || (narrower && !grouped.value))) reveal(props.selected)
  drawSoon()
})
onMounted(()=>observer.observe(canvas.value!))
onUnmounted(()=>{observer.disconnect();cancelAnimationFrame(frame)})
</script>

<template>
  <div class="point-map">
    <canvas ref="canvas" aria-label="知识点引用图" @wheel.prevent="wheel"
      @pointerdown="down" @pointermove="move" @pointerup="up" @pointerleave="hover()"
      @pointercancel="cancel" @lostpointercapture="cancel"/>
    <div v-if="points.length" class="levels" role="group" aria-label="云图层级">
      <button v-for="(name,key) in layers" :key="key" :aria-pressed="layer===key" @click="goTo(key)">{{ name }}</button>
    </div>
    <button v-if="links.length" class="trace" @click="emit('trace',links)"><ListTree/>引用清单</button>
    <div class="legend"><i/>亮点<i/>灰点</div>
    <div class="zoom">
      <button aria-label="缩小云图" :disabled="scale<=low" @click="zoom(0.8)"><Minus/></button>
      <span>{{ Math.round(scale*100) }}%</span>
      <button aria-label="放大云图" :disabled="scale>=high" @click="zoom(1.25)"><Plus/></button>
      <button aria-label="适应画布" title="适应画布" @click="fit"><Maximize/></button>
    </div>
  </div>
</template>

<style scoped>
.point-map {
  position:relative; min-width:0; min-height:0; width:100%; height:100%; overflow:hidden;
  background:radial-gradient(#dce5f3 0.85px, transparent 1px) center / 24px 24px #f9fbff;
}
canvas { display:block; width:100%; height:100%; cursor:grab; touch-action:none }
canvas:active { cursor:grabbing }
.legend,.zoom,.levels,.trace { position:absolute; display:flex; align-items:center; font-size:12px; color:var(--muted) }
.legend { left:16px; bottom:22px; gap:6px; pointer-events:none }
i { width:10px; height:10px; border-radius:50%; background:var(--accent) }
i+i { margin-left:8px; border:2px solid #94a0b5; background:#f3f6fa }
.zoom,.levels,.trace { background:white; border:1px solid #dce3ef; border-radius:9px; padding:3px; box-shadow:0 2px 6px #243e7310 }
.zoom { bottom:14px; right:16px }
.zoom button { width:30px; height:30px; padding:0; color:#53647f }
.zoom button:last-child { border-left:1px solid var(--line); border-radius:0 6px 6px 0; margin-left:2px }
.zoom span { min-width:42px; text-align:center; font-variant-numeric:tabular-nums }
.levels { top:14px; left:14px }
.levels button { height:28px; color:#526078; font-size:13px }
.levels button[aria-pressed=true] { background:var(--pale); color:var(--accent); font-weight:550 }
.trace { top:14px; right:14px; padding:0 10px; color:#3d5b8a }
@media(max-width:1000px) { .trace { top:57px } }
</style>
