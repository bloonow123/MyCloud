<script setup lang="ts">
import {onMounted,onUnmounted,ref} from 'vue'
import {getCurrentWindow} from '@tauri-apps/api/window'
import {invoke} from '@tauri-apps/api/core'
import {Copy,Minus,Square,X} from '@lucide/vue'

defineProps<{busy:boolean}>()
const emit=defineEmits<{exit:[];warn:[message:string]}>()
const app=getCurrentWindow()
const hitArea=ref<HTMLElement>()
const maximized=ref(false)
let frame=0
let resizing=0

// Report actual physical bounds, not an assumed display scale. Windows
// needs a native hit target for Snap; the HTML button is the fallback.
function position(){
  cancelAnimationFrame(frame)
  frame=requestAnimationFrame(()=>{
    const rect=hitArea.value?.getBoundingClientRect()
    if(!rect)return
    const scale=window.devicePixelRatio
    void invoke('snap_button',{
      right:Math.round((innerWidth-rect.right)*scale),
      width:Math.round(rect.width*scale),
      height:Math.round(rect.height*scale),
    }).catch(()=>{ /* Native snapping is optional. */ })
  })
}
async function resize(){
  const id=++resizing
  position()
  try{
    const value=await app.isMaximized()
    if(id===resizing)maximized.value=value
  }catch{ /* The toggle itself does not depend on the icon. */ }
}
async function control(minimize=false){
  try{
    if(minimize)await app.minimize()
    else await app.toggleMaximize()
  }catch{emit('warn','无法操作窗口，请重试。')}
}
// A dialog removed by v-if need not emit a native close event. Observe the
// hit area itself so it is restored when the last modal disappears.
const observer=new ResizeObserver(position)
onMounted(()=>{
  void resize()
  window.addEventListener('resize',resize)
  observer.observe(hitArea.value!)
})
onUnmounted(()=>{
  cancelAnimationFrame(frame)
  window.removeEventListener('resize',resize)
  observer.disconnect()
})
</script>

<template>
  <div class="caption" role="group" aria-label="窗口控制">
    <button aria-label="最小化" title="最小化" @click="control(true)"><Minus/></button>
    <button class="maximize" :aria-label="maximized?'还原窗口':'最大化'" @click="control()">
      <span ref="hitArea" class="hit" aria-hidden="true"></span>
      <Copy v-if="maximized" class="restore"/><Square v-else/>
    </button>
    <button class="exit" aria-label="关闭 MyCloud" title="关闭 (Alt+F4)" :disabled="busy" @click="emit('exit')"><X/></button>
  </div>
</template>

<style scoped>
.caption {position:absolute;inset:0 0 auto auto;display:flex;height:var(--caption-height);width:var(--caption-width);z-index:6;user-select:none}
.caption button {flex:1;height:100%;border-radius:0;padding:0;color:var(--ink)}
.caption svg {width:15px;height:15px;stroke-width:1.55}
.caption .restore {transform:scaleX(-1)}
.maximize {position:relative}
.hit {position:absolute;inset:0;pointer-events:none}
:global(body:has(dialog[open]) .caption .hit) {display:none}
.caption button:hover:not(:disabled){background:#20363114}
.caption .exit:hover:not(:disabled){background:#c42b1c;color:white}
</style>
