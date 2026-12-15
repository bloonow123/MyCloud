<script setup lang="ts">
import { computed, nextTick, onDeactivated, ref, shallowRef } from 'vue'
import { ArrowRight, BookOpen, X } from '@lucide/vue'
import { bindingLabel, sameSource, type KnowledgePoint } from './points'
import type { Citation, Connection } from './citations'

const props = defineProps<{byId:ReadonlyMap<string,KnowledgePoint>}>()
const emit = defineEmits<{active:[value:boolean]; select:[id:string]; read:[citation:Citation]}>()
const modal = ref<HTMLDialogElement>()
const entries = shallowRef<Connection[]>([])
const search = ref('')
const limit = ref(40)
const rows = computed(()=>{
  const q=search.value.trim().toLowerCase()
  const results=[]
  for (const edge of entries.value) {
    for (const item of edge.items) {
      const source=props.byId.get(item.source), target=props.byId.get(item.link.target)
      if (!source || !target) continue
      if (q && ![source.name,target.name,edge.fromName,edge.toName,item.link.context]
          .some(s=>s.toLowerCase().includes(q))) continue
      const binding=item.link.evidence && source.bindings.find(b=>sameSource(b,item.link.evidence))
      results.push({edge,item,source,target,binding})
    }
  }
  return results
})

async function open(edges:Connection[]) {
  entries.value=edges
  search.value=''
  limit.value=40
  emit('active',true)
  await nextTick()
  modal.value?.showModal()
}
defineExpose({open})
function close() {
  modal.value?.close()
  entries.value=[]
  emit('active',false)
}
onDeactivated(close)
</script>

<template>
  <dialog ref="modal" aria-label="引用清单" @cancel.prevent="close" @click.self="close">
    <div class="card">
      <button class="icon close" aria-label="关闭引用清单" @click="close"><X/></button>
      <h2>引用清单 <span>{{ rows.length }} 处</span></h2>
      <input v-model="search" type="search" aria-label="筛选引用" placeholder="查找领域、知识点或引用说明" @input="limit=40">
      <div class="results">
        <p v-if="!rows.length">没有匹配的引用。</p>
        <article v-for="({edge,item,source,target,binding},i) in rows.slice(0,limit)" :key="i">
          <small v-if="!i || edge!==rows[i-1].edge">{{ edge.fromName }} → {{ edge.toName }} · {{ edge.items.length }} 处</small>
          <div class="relation">
            <button @click="close();emit('select',source.id)">{{ source.name }}</button>
            <ArrowRight/><button @click="close();emit('select',target.id)">{{ target.name }}</button>
          </div>
          <p>{{ item.link.context }}</p>
          <button v-if="binding?.state==='ok'" class="read" @click="close();emit('read',item)"><BookOpen/>打开出处：{{ bindingLabel(binding) }}</button>
          <span v-else>{{ item.link.evidence ? '原文已失效，需核实' : '仅有说明 · 未指定原文' }}</span>
        </article>
        <button v-if="rows.length>limit" @click="limit+=40">显示更多引用</button>
      </div>
    </div>
  </dialog>
</template>

<style scoped>
dialog { width:min(610px,94vw); background:var(--mc-paper,white) }
.card { max-width:none; display:flex; flex-direction:column; max-height:85dvh; background:inherit }
span,small { font-weight:400; font-size:12px; color:var(--muted) }
input { font:inherit; padding:10px 12px; border:1px solid var(--line); border-radius:7px; outline-color:var(--accent) }
.results { overflow:auto; margin-top:12px; overflow-wrap:anywhere }
article { padding:11px 4px; border-bottom:1px solid var(--line) }
.relation { display:flex; align-items:center; gap:8px; margin-top:4px }
.relation svg { color:#ae402d }
button:not(.close) { color:var(--accent); white-space:normal; height:auto; padding:4px 0; text-align:left; overflow-wrap:anywhere }
.read { font-size:13px }
.card article p { margin:3px 0 5px; color:var(--ink) }
</style>
