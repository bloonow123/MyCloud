<script setup lang="ts">
import { computed, nextTick, ref } from 'vue'
import { BookOpen, ScanText, X } from '@lucide/vue'
import PointMap from '../PointMap.vue'
import TraceDialog from '../TraceDialog.vue'
import { atlasSample } from './atlasSample'

const emit = defineEmits<{ open:[id:'welcome'|'long'|'scratch'] }>()
const {points,tree,excerpts}=atlasSample()
const byId=new Map(points.map(point=>[point.id,point]))
const links=points.reduce((sum,p)=>sum+p.references.length,0)
const map=ref<InstanceType<typeof PointMap>>()
const trace=ref<InstanceType<typeof TraceDialog>>()
const selected=ref<string>()
const point=computed(()=>selected.value && byId.get(selected.value))
const excerpt=computed(()=>{
  const current=point.value
  if (!current) return ''
  if (!current.binding) return current.description
  return excerpts.get(current.binding.note) ?? ''
})

function choose(id:string) {
  if (selected.value===id) map.value?.reveal(id)
  else selected.value=id
}

async function showExcerpt(id:string) {
  selected.value=id
  await nextTick()
  map.value?.showExcerpt()
}
</script>

<template>
  <div class="atlas">
    <PointMap ref="map" :tree="tree" :points="points" :selected="selected" :excerpt="excerpt"
      :matches="null" :local-count="0" @select="choose" @trace="edges=>trace?.open(edges)"/>
    <div class="caption">
      <span class="sample">合成样例</span>
      <div v-if="point" class="summary" aria-live="polite">
        <strong>{{ point.name }}</strong>
        <span :title="excerpt">{{ excerpt }}</span>
      </div>
      <div v-else class="summary">
        <strong>{{ points.length.toLocaleString() }} 个知识点 · {{ links.toLocaleString() }} 处引用</strong>
        <span>点选岛屿逐层展开，点击箭头追查引用。</span>
      </div>
      <template v-if="point">
        <button @click="showExcerpt(point.id)"><ScanText/>{{ point.binding ? '查看摘录' : '查看简介' }}</button>
        <button class="icon" aria-label="取消选择知识点" @click="selected=undefined"><X/></button>
      </template>
      <button @click="emit('open','welcome')"><BookOpen/>打开示例笔记</button>
    </div>
    <TraceDialog ref="trace" :by-id="byId" @select="choose" @read="showExcerpt($event.from)"/>
  </div>
</template>

<style scoped>
.atlas {
  --accent:#14675f; --line:#e1e9e8; --muted:#657774; --ink:#243c3c;
  display:flex; flex:1; flex-direction:column; min-width:0; min-height:0; height:100%;
}
.point-map { flex:1 }
.caption {
  display:flex; gap:10px; align-items:center; border-top:1px solid var(--line);
  min-height:66px; padding:9px 16px; color:var(--muted); font-size:13px;
}
.sample { white-space:nowrap; padding:4px 7px; background:#eaf4ef; color:var(--accent); border-radius:5px }
.summary { flex:1; min-width:0; line-height:1.65 }
.summary strong,.summary span { display:block; white-space:nowrap; text-overflow:ellipsis; overflow:hidden }
.summary strong { font-weight:600; color:var(--ink) }
.caption button { color:var(--accent) }
.caption button:hover { background:#edf5f1 }
</style>
