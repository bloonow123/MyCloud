<script setup lang="ts">
import {computed, onMounted, onUnmounted, ref} from 'vue'

const key='mycloud:desktop:sidebarWidth'
const minimum=196
const screen=ref(window.innerWidth)
const maximum=computed(()=>Math.max(minimum,Math.min(560,screen.value-480)))
const clamp=(n:number)=>Math.min(maximum.value,Math.max(minimum,n))
const preferred=ref<number>()
try {
  const saved=Number(localStorage.getItem(key))
  if(Number.isInteger(saved)&&saved>=minimum&&saved<=560)preferred.value=saved
} catch { /* Storage is optional. */ }
const width=computed(()=>clamp(preferred.value??Math.round(Math.max(220,Math.min(264,screen.value*.192)))))
function resize(){screen.value=window.innerWidth}
onMounted(()=>window.addEventListener('resize',resize))
onUnmounted(()=>window.removeEventListener('resize',resize))

const drag=ref<{id:number;x:number;start:number;previous?:number}>()
function begin(e:PointerEvent){
  if(e.button!==0||drag.value)return
  const divider=e.currentTarget as HTMLElement
  divider.setPointerCapture(e.pointerId)
  drag.value={id:e.pointerId,x:e.clientX,start:width.value,previous:preferred.value}
}
function move(e:PointerEvent){
  const d=drag.value
  if(d?.id===e.pointerId)preferred.value=clamp(Math.round(d.start+e.clientX-d.x))
}
function save(value?:number){
  preferred.value=value
  try {
    if(value===undefined)localStorage.removeItem(key)
    else localStorage.setItem(key,String(value))
  } catch { /* Keep the in-memory preference. */ }
}
function end(e:PointerEvent){
  if(drag.value?.id!==e.pointerId)return
  if(e.type==='pointerup')save(preferred.value)
  else preferred.value=drag.value.previous
  drag.value=undefined
}
</script>

<template>
  <div class="side-pane" :class="{dragging:drag}" :style="{width:width+'px'}">
    <aside><slot/></aside>
    <div class="divider" role="separator" tabindex="0" aria-label="侧栏宽度" aria-orientation="vertical"
      :aria-valuemin="minimum" :aria-valuemax="maximum" :aria-valuenow="width"
      title="拖动调整侧栏宽度，双击恢复默认"
      @pointerdown.prevent="begin" @pointermove="move" @pointerup="end" @lostpointercapture="end"
      @pointercancel="end" @dblclick="save()" @keydown.left.prevent="save(clamp(width-10))"
      @keydown.right.prevent="save(clamp(width+10))" @keydown.enter.prevent="save()"/>
  </div>
</template>

<style scoped>
.side-pane { position:relative; flex:none; min-height:0; container-type:inline-size }
aside { --inset:14px; width:100%; height:100%; padding:0 var(--inset) 7px; font-size:13px; overflow-y:auto }
.divider { position:absolute; inset:0 -4px 0 auto; width:9px; z-index:5; cursor:col-resize; touch-action:none; user-select:none }
.divider::before { content:""; display:block; margin:auto; width:3px; height:100%; transition:background .1s }
.divider:hover::before,.divider:focus-visible::before,.dragging .divider::before { background:var(--accent) }
.dragging { user-select:none }
@container (max-width:214px) {
  aside { --inset:9px }
}
</style>
