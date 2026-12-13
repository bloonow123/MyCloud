<script setup lang="ts">
import { computed, onMounted, onUnmounted, reactive, ref, shallowRef, watch } from 'vue'
import { ArrowLeft, ChartNetwork, ChevronRight, FileText, MapPin, Maximize, Minus, Plus, Search, X } from '@lucide/vue'
import { layout, type Bridge, type Layout, type Point, type Position, type TopicData } from './mapLayout'
import { paint, type Hit } from './mapCanvas'

defineEmits<{close: []}>()
type Article = { id:string|null, topic:string, title:string, text:string }
type Matches = { ids:string[], results:Article[] }
const graph = shallowRef<Layout>()
const canvas = ref<HTMLCanvasElement>()
const camera = reactive({scale:1,x:0,y:0})
const busy = ref(false)
const searching = ref(false)
const query = ref('')
const results = shallowRef<Article[]>([])
const hits = shallowRef<Set<string>|null>(null)
const article = shallowRef<Article>()
const crossing = shallowRef<Bridge>()
const error = ref('')
const count = computed(()=>graph.value?.points.size || 0)
const selected = computed(()=>article.value?.id ? graph.value?.points.get(article.value.id) : undefined)
let hover:Hit|undefined
let boxes:ReturnType<typeof paint> = []
let frame = 0, searchVersion = 0
function repaint() {
  if (frame) return
  frame=requestAnimationFrame(()=>{
    frame=0
    if(canvas.value && graph.value) boxes=paint(canvas.value,graph.value,camera,hits.value,selected.value,hover)
  })
}
const resize = new ResizeObserver(repaint)
onMounted(()=>{
  resize.observe(canvas.value!)
  void load(500)
})
onUnmounted(()=>{
  searchVersion++
  resize.disconnect()
  cancelAnimationFrame(frame)
})
watch([selected,hits],repaint)
watch(query,search)

async function search() {
  const ticket=++searchVersion
  const q=query.value.trim()
  article.value=crossing.value=undefined
  results.value=[]
  hits.value=null
  searching.value=!!q
  if (busy.value || !graph.value) return
  error.value=''
  if (!q) return
  try {
    const response=await fetch('/api/topic-search?count='+count.value+'&q='+encodeURIComponent(q))
    if (!response.ok) throw new Error()
    const matches:Matches=await response.json()
    if (ticket!==searchVersion) return
    hits.value=new Set(matches.ids)
    results.value=matches.results
  } catch {
    if(ticket===searchVersion) error.value='检索失败，请重新输入。'
  } finally {
    if(ticket===searchVersion) searching.value=false
  }
}
async function load(size:number) {
  if(busy.value) return
  busy.value=true
  error.value=''
  searchVersion++
  try {
    const response=await fetch('/api/topics?count='+size)
    if(!response.ok) throw new Error()
    const data:TopicData=await response.json()
    graph.value=layout(data,size>=5000)
    if(size===500 || size===5000) reset()
    hover=undefined
    repaint()
  } catch {
    error.value='未能读取样例。请检查服务后重新选择点数。'
  } finally {
    busy.value=false
    searching.value=false
  }
  if (!error.value) await search()
}

function reset(){
  Object.assign(camera,{scale:1,x:0,y:0})
  repaint()
}
function zoom(ratio:number, x=0, y=0) {
  const next=Math.max(.65,Math.min(24,camera.scale*ratio))
  const factor=next/camera.scale
  camera.x=x+(camera.x-x)*factor
  camera.y=y+(camera.y-y)*factor
  camera.scale=next
  hover=undefined
  repaint()
}
function center(point:Position, scale:number) {
  const el=canvas.value!
  const k=Math.min(el.clientWidth/1060,el.clientHeight/710)*scale
  Object.assign(camera,{scale,x:-point.x*k,y:-point.y*k})
  hover=undefined
  repaint()
}
function wheel(e:WheelEvent){
  const el=canvas.value!
  const delta=e.deltaY*(e.deltaMode?16:1)
  zoom(Math.exp(Math.min(.45, Math.max(-.45,-delta*.0018))),e.offsetX-el.clientWidth/2,e.offsetY-el.clientHeight/2)
}
function show(point:Point){
  article.value={id:point.id,title:point.title,topic:point.domain.title,text:point.text}
}
function other(link:Point['links'][number]){
  return link.from===selected.value?link.to:link.from
}
function pick(e:PointerEvent) {
  let hit:Hit|undefined, best=Infinity
  for (const box of boxes) {
    const dx=e.offsetX-box.x, dy=e.offsetY-box.y
    if(dx<0 || dx>box.w || dy<0 || dy>box.h) continue
    if (box.w!==box.h) hit=box.target // Labels are painted over the points.
    else {
      const distance=Math.hypot(dx-box.w/2,dy-box.h/2)
      if(distance<best){best=distance;hit=box.target}
    }
  }
  return hit
}
let drag:{pointer:number, x:number, y:number, startX:number, startY:number}|undefined
function start(e:PointerEvent){
  if(e.button!==0 || drag) return
  canvas.value!.setPointerCapture(e.pointerId)
  drag={pointer:e.pointerId,x:e.clientX,y:e.clientY,startX:camera.x,startY:camera.y}
}
function move(e:PointerEvent){
  if(drag) {
    if(drag.pointer!==e.pointerId) return
    camera.x=drag.startX+e.clientX-drag.x
    camera.y=drag.startY+e.clientY-drag.y
    hover=undefined
    repaint()
    return
  }
  const next=pick(e)
  if(next!==hover) {
    hover=next
    canvas.value!.style.cursor=next?'pointer':'grab'
    repaint()
  }
}
function end(e:PointerEvent){
  if(!drag || e.pointerId!==drag.pointer) return
  const click=Math.hypot(e.clientX-drag.x,e.clientY-drag.y)<4
  drag=undefined
  if(!click) return
  const item=pick(e)
  if(!item) return
  if('points' in item) center(item,graph.value?.dense?4:2)
  else if('hub' in item) show(item)
  else {article.value=undefined; crossing.value=item}
}
function keys(e:KeyboardEvent){
  if(e.key==='+' || e.key==='=') zoom(1.4)
  else if(e.key==='-') zoom(1/1.4)
  else if(e.key==='0') reset()
  else if(e.key.startsWith('Arrow')) {
    if(e.key==='ArrowDown') camera.y-=50
    if(e.key==='ArrowUp') camera.y+=50
    if(e.key==='ArrowLeft') camera.x+=50
    if(e.key==='ArrowRight') camera.x-=50
    repaint()
  }else return
  e.preventDefault()
}
</script>

<template>
  <div class="map-lab">
    <div class="map-head">
      <button @click="$emit('close')"><ArrowLeft/>返回编辑器</button>
      <h1><ChartNetwork/>云图实验</h1>
      <span class="caption">合成样例 · 仅用于验证布局与检索</span>
      <div class="sizes">
        <button v-for="n in [500,5000]" :key="n" :disabled="busy"
          :aria-pressed="count===n || count===n+10" @click="load(n)">{{ n===500?'500':'5,000' }} 点</button>
      </div>
      <button class="add" :disabled="busy || count%500!==0 || !count" @click="load(count+10)"><Plus/>追加 10 点</button>
    </div>
    <div class="surface">
      <div class="sidebar">
        <label class="query"><Search/>
          <input v-model="query" aria-label="搜索知识点和正文" placeholder="搜索知识点和正文" maxlength="120">
          <button v-if="query" @click="query=''" aria-label="清空搜索"><X/></button>
        </label>
        <p v-if="error" role="alert">{{error}}</p>
        <div class="scroll" v-else-if="article" :key="article.title">
          <button class="back" @click="article=undefined"><ArrowLeft/>返回列表</button>
          <div class="paper-text">
            <small>{{article.topic}} · {{article.id?'原文节选':'未建点正文'}}</small>
            <h2>{{article.title}}</h2><p>{{article.text}}</p>
            <button v-if="selected" @click="center(selected, graph?.dense ? 9 : 4)"><MapPin/>定位到点</button>
          </div>
          <h3 v-if="selected?.links.length">模拟引用 · {{selected.links.length}} 组</h3>
          <button v-for="l in selected?.links" :key="l.from.id+'>'+l.to.id" class="row-button" @click="show(other(l))">
            <span>{{l.from===selected?'引用':'来自'}} · {{other(l).title}}</span>
            <small v-if="l.count>1">{{l.count}} 处</small><ChevronRight/>
          </button>
        </div>
        <div v-else-if="crossing" class="scroll">
          <button class="back" @click="crossing=undefined"><ArrowLeft/>返回列表</button>
          <h3>{{crossing.a.title}} × {{crossing.b.title}} · {{crossing.count}} 处</h3>
          <button class="item" v-for="l in crossing.links" :key="l.from.id" @click="show(l.from)">
            <b>{{l.from.title}}</b><small>引用 {{l.to.title}} · {{l.count}} 处</small>
          </button>
        </div>
        <div v-else-if="query.trim()" class="scroll map-results">
          <h3 aria-live="polite">{{searching?'检索中…':(hits?.size || 0)+' 个点命中 · '+results.length+' 条摘录'}}</h3>
          <p v-if="!searching && !results.length">没有匹配的笔记。</p>
          <button class="item" v-for="r in results" :key="r.id || r.title" @click="article=r">
            <b>{{r.title}}</b><small>{{r.topic}} {{r.id?'':'· 未建点'}}</small><p>{{r.text}}</p>
          </button>
        </div>
        <div v-else-if="graph" class="scroll">
          <h3>领域分布</h3>
          <button v-for="d in graph.domains" :key="d.id" class="row-button" @click="center(d, graph.dense?4:2)">
            <i :style="{background:d.color}"/><span>{{d.title}}</span><small>{{d.points.length}}</small><ChevronRight/>
          </button>
          <h3>跨领域引用</h3>
          <button v-for="b in graph.bridges" :key="b.a.id+'-'+b.b.id" class="row-button" @click="crossing=b">
            <span>{{b.a.title}} · {{b.b.title}}</span><small>{{b.count}}</small><ChevronRight/>
          </button>
          <h3>试试搜索</h3>
          <button class="sample" v-for="q in ['Linux','监听端口','ss','栈']" :key="q" @click="query=q">{{q}}</button>
        </div>
      </div>
      <div class="stage">
        <canvas ref="canvas" tabindex="0" aria-label="知识云图，可拖动或用方向键平移，滚轮或加减键缩放"
          :data-count="count" :data-hits="hits?.size || 0" :data-selected="selected?.id || ''"
          :data-scale="camera.scale" :data-x="camera.x" :data-y="camera.y"
          @pointerdown="start" @pointermove="move" @pointerup="end" @pointercancel="drag=undefined"
          @pointerleave="hover=undefined;repaint()" @wheel.prevent="wheel" @keydown="keys"/>
        <div v-if="graph" class="summary">{{ count.toLocaleString() }} 个知识点 · {{ graph.total.toLocaleString() }} 处模拟引用</div>
        <span v-if="busy" class="wait">正在准备云图…</span>
        <span class="hint">滚轮缩放 · 拖动平移 · 点击查看</span>
        <div class="zoom">
          <button aria-label="缩小" @click="zoom(1/1.4)"><Minus/></button>
          <span>{{Math.round(camera.scale*100)}}%</span>
          <button aria-label="放大" @click="zoom(1.4)"><Plus/></button>
          <button aria-label="回到全景" title="回到全景" @click="reset"><Maximize/></button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.map-lab {height:100dvh;display:flex;flex-direction:column}
.map-head,.sizes,.zoom,.query,h1 {display:flex;align-items:center;gap:7px}
.map-head {height:63px;flex-shrink:0;padding:0 24px 0 15px;border-bottom:1px solid var(--line)}
.map-head>button,.back {color:#55647b}
h1 {font-size:17px;padding-left:20px;border-left:1px solid var(--line);margin:0 12px 0 6px}
h1 svg,.back {color:var(--accent)}
.sizes {margin-left:auto;background:#eff2f7;border-radius:8px;padding:3px;gap:2px}
.sizes button {height:29px;font-size:13px;color:#5a6a81;padding-inline:13px}
.sizes button[aria-pressed=true] {background:white;color:var(--accent);box-shadow:0 1px 3px #192e5d1c}
.add {font-size:13px}
.surface {flex:1;min-height:0;display:grid;grid-template-columns:clamp(255px,22vw,318px) 1fr}
.sidebar {display:flex;flex-direction:column;min-height:0;border-right:1px solid var(--line)}
.query {height:38px;background:#f6f8fc;margin:20px 17px 0;border:1px solid var(--line);border-radius:8px;padding:0 11px;color:var(--muted);flex-shrink:0}
.query:focus-within {border-color:#6996ee}
.query button {padding:0}
input {width:100%;min-width:0;color:var(--ink);outline:none;background:none;border:0}
.scroll {padding:0 14px 20px;overflow:auto}
h3 {color:var(--muted);font-size:13px;font-weight:500;margin:22px 9px 9px}
.row-button {justify-content:flex-start;width:100%;height:36px;gap:9px;color:#3a4961}
.row-button span {overflow:hidden;text-overflow:ellipsis}
.row-button small {margin-left:auto}
.row-button svg {width:14px;color:#a2aec1}
.row-button i {width:9px;height:9px;flex-shrink:0}
.sample {font-size:12px;padding:0 10px;height:26px;border-radius:6px;background:#f2f6ff;color:var(--accent);margin:0 5px 6px 0}
.item {display:block;width:100%;text-align:left;white-space:normal;height:auto;margin-top:6px;padding:10px}
.item b {font-size:14px;font-weight:600}
.item small {display:block;margin-top:4px}
.item p {overflow:hidden;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;margin-top:6px;line-height:1.6}
p {line-height:1.8;color:#4a5870;font-size:13px;overflow-wrap:anywhere;white-space:pre-wrap}
.caption,small,.summary,.hint {font-size:12px;color:var(--muted);font-variant-numeric:tabular-nums}
.back {margin:10px 0 0}
.paper-text {padding:16px 10px;border-bottom:1px solid var(--line)}
.paper-text h2 {font-size:19px;margin:9px 0}
.paper-text p {font-size:15px;line-height:1.9;color:var(--ink)}
.paper-text button {padding:0 8px;background:var(--pale);color:var(--accent);margin-top:12px;font-size:13px}
.stage {position:relative;min-width:0;min-height:0;overflow:hidden;background:radial-gradient(#dbe3f2 .7px, transparent .9px) 0 0/20px 20px,#f8faff}
canvas {width:100%;height:100%;display:block;cursor:grab;touch-action:none;outline-offset:-3px}
canvas:active {cursor:grabbing}
.hint,.summary,.wait,.zoom {position:absolute;border-radius:8px;background:white;border:1px solid var(--line);box-shadow:0 2px 8px #192e5d08}
.summary,.hint,.wait {padding:8px 12px;pointer-events:none}
.summary {top:16px;left:18px}
.hint {bottom:16px;left:18px}
.wait {top:50%;left:50%}
.zoom {right:18px;bottom:16px;gap:2px;padding:2px;color:#445369;user-select:none}
.zoom button {width:32px;padding:0}
.zoom span {width:49px;text-align:center;font-size:12px;font-variant-numeric:tabular-nums}
@media(max-width:880px){
  .caption,.hint {display:none}
  .surface {grid-template-columns:222px 1fr}
  .map-head {padding:0 5px}
  h1 {padding-left:9px}
}
</style>
