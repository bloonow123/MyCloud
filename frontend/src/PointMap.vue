<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue'
import { Maximize, Minus, Plus } from '@lucide/vue'
import { matchesPoint, type KnowledgePoint } from './points'
import type { PageTreeState } from './tree'

const props = defineProps<{
  points:readonly KnowledgePoint[]
  selected?:string
  query:string
  tree:PageTreeState
}>()
const emit = defineEmits<{ select:[id:string] }>()

type Position = { x:number; y:number }
type Dot = Position & { point:KnowledgePoint; root?:string }
type Edge = { from:string; to:string; count:number }
const canvas = ref<HTMLCanvasElement>()
let dots = new Map<string,Dot>()
let edges:Edge[] = []
let hovered = ''

// Layout is independent of zoom, search and focus. Reuse surviving positions
// and place only new points in free slots near their topic and neighbours.
const offsets = [[184,0],[-184,0],[92,140],[-92,140],[92,-140],[-92,-140]]
function layout() {
  const next = new Map<string,Dot>()
  const occupied = new Set<string>()
  const free = new Map<string,Position>([['0,0',{x:0,y:0}]])
  const roots = new Map<string,Position>()
  const neighbours = new Map(props.points.map(p=>[p.id,new Set<string>()]))
  const links = new Map<string,Edge>()

  function place(point:KnowledgePoint, position:Position) {
    const {x,y} = position
    const binding = point.bindings.find(b=>b.state==='ok')
    const root = binding && props.tree.path(binding.note)[0]
    if (root && !roots.has(root.id)) roots.set(root.id,{x,y})
    next.set(point.id,{point,x,y,root:root?.title})
    occupied.add(x+','+y)
    free.delete(x+','+y)
    for (const [dx,dy] of offsets) {
      const key = (x+dx)+','+(y+dy)
      if (!occupied.has(key)) free.set(key,{x:x+dx,y:y+dy})
    }
  }

  for (const point of props.points) {
    const old = dots.get(point.id)
    if (old) place(point,old)
    for (const {target} of point.references) {
      if (point.id===target || !neighbours.has(target)) continue
      neighbours.get(point.id)!.add(target)
      neighbours.get(target)!.add(point.id)
      const key = point.id+':'+target
      const existing = links.get(key)
      if (existing) existing.count++
      else links.set(key,{from:point.id,to:target,count:1})
    }
  }
  for (const point of props.points) {
    if (next.has(point.id)) continue
    const binding = point.bindings.find(b=>b.state==='ok')
    const root = binding && props.tree.path(binding.note)[0]
    const group = root && roots.get(root.id)
    let x = 0, y = 0, weight = 0.25
    for (const id of neighbours.get(point.id)!) {
      const neighbour = next.get(id)
      if (neighbour) { x+=neighbour.x; y+=neighbour.y; weight++ }
    }
    if (group) { x+=2*group.x; y+=2*group.y; weight+=2 }
    let best:Position|undefined, distance = Infinity
    for (const slot of free.values()) {
      const score = (slot.x-x/weight)**2 + (slot.y-y/weight)**2
      if (score<distance) { best=slot; distance=score }
    }
    place(point,best!)
  }
  dots = next
  edges = [...links.values()]
  if (hovered && !dots.has(hovered)) hovered=''
  if (!dots.size) moved = false
  if (!moved) fit()
  drawSoon()
}

let width = 0, height = 0, cx = 0, cy = 0
let moved = false, frame = 0
const scale = ref(1)
const low = 0.08, high = 2.5
const clamp = (z:number) => Math.max(low,Math.min(high,z))
function project(p:Position) {
  return {x:width/2+(p.x-cx)*scale.value,y:(height-44)/2+(p.y-cy)*scale.value}
}
function fit() {
  moved = false
  if (!width || !height || !dots.size) return
  let left=Infinity, right=-Infinity, top=Infinity, bottom=-Infinity
  for (const {x,y} of dots.values()) {
    left=Math.min(left,x); right=Math.max(right,x)
    top=Math.min(top,y); bottom=Math.max(bottom,y)
  }
  cx=(left+right)/2; cy=(top+bottom)/2
  scale.value=clamp(Math.min(1.2,(width-34)/(right-left+156),(height-86)/(bottom-top+86)))
  drawSoon()
}
function zoom(factor:number, x=width/2, y=(height-44)/2) {
  const next = clamp(scale.value*factor)
  // The world position under the pointer should not move during wheel zoom.
  const delta = 1/scale.value-1/next
  cx+=(x-width/2)*delta; cy+=(y-(height-44)/2)*delta
  moved=true
  scale.value=next
  drawSoon()
}
function wheel(event:WheelEvent) {
  zoom(event.deltaY>0 ? 1/1.16 : 1.16,event.offsetX,event.offsetY)
}

let hits:{id:string;x:number;y:number;half:number}[]=[]
function drawSoon() {
  if (!frame) frame=requestAnimationFrame(draw)
}
function draw() {
  frame=0
  const el=canvas.value, ctx=el?.getContext('2d')
  if (!el || !ctx || !width || !height) return
  const ratio=window.devicePixelRatio || 1
  if (el.width!==Math.round(width*ratio)) el.width=Math.round(width*ratio)
  if (el.height!==Math.round(height*ratio)) el.height=Math.round(height*ratio)
  ctx.setTransform(ratio,0,0,ratio,0,0)
  ctx.clearRect(0,0,width,height)
  const zoom=scale.value, focus=hovered || props.selected
  const neighbours = new Set<string>()
  const positions = new Map<string,Position>()
  for (const [id,dot] of dots) positions.set(id,project(dot))
  const font = '"Segoe UI", "Microsoft YaHei UI", sans-serif'
  ctx.textAlign='center'
  ctx.textBaseline='middle'
  const circle = (x:number,y:number,radius:number,color:string) => {
    ctx.fillStyle=color
    ctx.beginPath(); ctx.arc(x,y,radius,0,Math.PI*2); ctx.fill()
  }

  // Offset each direction to its right: a reciprocal pair stays readable.
  // Counts refer to explicit citations, never co-occurrence in a document.
  for (const edge of edges) {
    const a=positions.get(edge.from)!, b=positions.get(edge.to)!
    if (Math.max(a.x,b.x)<-32 || Math.min(a.x,b.x)>width+32 ||
        Math.max(a.y,b.y)<-32 || Math.min(a.y,b.y)>height+32) continue
    const active=edge.from===focus || edge.to===focus
    if (active) { neighbours.add(edge.from); neighbours.add(edge.to) }
    const dx=b.x-a.x, dy=b.y-a.y, len=Math.hypot(dx,dy)
    const bend=Math.min(18,len*0.1)
    const mx=(a.x+b.x)/2-dy/len*bend, my=(a.y+b.y)/2+dx/len*bend
    const color=active ? '#4f82dc' : '#b3c5e0'
    ctx.globalAlpha=focus && !active ? 0.4 : 1
    ctx.lineWidth=active ? 2 : 1.35
    ctx.strokeStyle=color
    ctx.beginPath(); ctx.moveTo(a.x,a.y)
    ctx.quadraticCurveTo(2*mx-(a.x+b.x)/2,2*my-(a.y+b.y)/2,b.x,b.y)
    ctx.stroke()
    if (len<58) continue
    const count=edge.count>1 && len>95
    ctx.save()
    ctx.translate(mx,my); ctx.rotate(Math.atan2(dy,dx))
    if (count) ctx.translate(18,0)
    ctx.fillStyle=color
    ctx.beginPath(); ctx.moveTo(5,0); ctx.lineTo(-4,4.5); ctx.lineTo(-4,-4.5); ctx.fill()
    ctx.restore()
    if (count) {
      circle(mx,my,10,color); circle(mx,my,9,'white')
      ctx.fillStyle=active ? '#2861d9' : '#627595'; ctx.font='600 11px '+font
      ctx.fillText(String(edge.count),mx,my,16)
    }
  }

  hits=[]
  const query=props.query.trim()
  const radius=Math.max(4,Math.min(15,zoom*11))
  const important = (id:string)=>id===focus || id===props.selected
  const visible=[...dots.values()].sort((a,b)=>Number(important(a.point.id))-Number(important(b.point.id)))
  for (const {point} of visible) {
    const {id,lit}=point, {x,y}=positions.get(id)!
    if (x< -94 || x>width+94 || y< -60 || y>height+40) continue
    const match=query && matchesPoint(point,query)
    const active=important(id)
    ctx.globalAlpha=active || match ? 1 : query || (focus && !neighbours.has(id)) ? 0.32 : 1
    const r=radius+(active ? 2 : 0)
    if (match) circle(x,y,r+10,'#ffedb4')
    if (active) {
      circle(x,y,r+6,'#7299ed')
      circle(x,y,r+4,'#eef4ff')
    }
    circle(x,y,r+2,'white')
    circle(x,y,r,lit ? '#2861d9' : '#94a0b5')
    if (!lit) circle(x,y,r*0.72,'#f3f6fa')
    if (lit) circle(x,y,r*0.31,'white')
    let half=0
    if (active || match || zoom>=0.5) {
      ctx.font=(active?'600 ':'500 ')+Math.max(11,Math.min(16,14*zoom))+'px '+font
      const limit=active ? 182 : Math.min(164,zoom*149)
      const chars=Array.from(point.name)
      let label=point.name
      while (chars.length && ctx.measureText(label).width>limit) {
        chars.pop()
        label=chars.join('')+'…'
      }
      half=ctx.measureText(label).width/2
      ctx.lineWidth=5; ctx.lineJoin='round'; ctx.strokeStyle='#f9fbff'
      ctx.strokeText(label,x,y+r+17)
      ctx.fillStyle=active ? '#245ac7' : '#344560'
      ctx.fillText(label,x,y+r+17)
    }
    hits.push({id,x,y,half})
  }
  ctx.globalAlpha=1
}

function hit(event:PointerEvent) {
  const x=event.offsetX,y=event.offsetY
  for (let i=hits.length-1;i>=0;i--) {
    const dot=hits[i]
    if (Math.hypot(x-dot.x,y-dot.y)<20 ||
      (dot.half && Math.abs(x-dot.x)<dot.half+4 && y>dot.y+12 && y<dot.y+46)) return dot.id
  }
  return ''
}
let drag:{pointer:number; x:number; y:number; cx:number; cy:number; panning:boolean}|undefined
function hover(id:string) {
  if (hovered===id || !canvas.value) return
  hovered=id
  const dot=dots.get(id)
  canvas.value.title=dot ? [dot.root,dot.point.name].filter(Boolean).join(' / ') : ''
  canvas.value.style.cursor=dot ? 'pointer' : ''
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
  hover('')
  cx=drag.cx-dx/scale.value; cy=drag.cy-dy/scale.value
  drawSoon()
}
function up(event:PointerEvent) {
  if (!drag || event.pointerId!==drag.pointer) return
  const id=hit(event)
  if (!drag.panning && id) emit('select',id)
  drag=undefined
}
function cancel() {
  drag=undefined
  hover('')
}

watch([()=>props.points,props.tree.notes],layout,{immediate:true})
watch(()=>props.query,drawSoon)
watch(()=>props.selected,id=>{
  const target=id && dots.get(id)
  if (target && width && height) {
    const {x,y}=project(target)
    if (x<64 || x>width-64 || y<24 || y>height-90) { cx=target.x; cy=target.y }
  }
  drawSoon()
})
const observer=new ResizeObserver(([entry])=>{
  width=entry.contentRect.width; height=entry.contentRect.height
  if (!moved) fit()
  drawSoon()
})
onMounted(()=>observer.observe(canvas.value!))
onUnmounted(()=>{ observer.disconnect(); cancelAnimationFrame(frame) })
</script>

<template>
  <div class="point-map">
    <canvas ref="canvas" aria-label="知识点引用图" @wheel.prevent="wheel"
      @pointerdown="down" @pointermove="move" @pointerup="up" @pointerleave="hover('')"
      @pointercancel="cancel" @lostpointercapture="cancel"/>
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
.legend, .zoom { position:absolute; display:flex; align-items:center; font-size:12px; color:var(--muted) }
.legend { left:16px; bottom:22px; gap:6px; pointer-events:none }
i { width:10px; height:10px; border-radius:50%; background:var(--accent) }
i+i { margin-left:8px; border:2px solid #94a0b5; background:#f3f6fa }
.zoom { bottom:14px; right:16px; background:white; border:1px solid var(--line); border-radius:9px; padding:2px; box-shadow:0 2px 6px #243e7310 }
.zoom button { width:30px; height:30px; padding:0; color:#53647f }
.zoom button:last-child { border-left:1px solid var(--line); border-radius:0 6px 6px 0; margin-left:2px }
.zoom span { min-width:42px; text-align:center; font-variant-numeric:tabular-nums }
</style>
