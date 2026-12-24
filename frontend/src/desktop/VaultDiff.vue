<script setup lang="ts">
import { computed, ref } from 'vue'
import { Copy } from '@lucide/vue'
import type { Side } from './vault'

const props=defineProps<{text:Record<Side,string>}>()
const feedback=ref('')
const full=ref(false)
const titles={local:'本机',remote:'云端'}
const sides=['local','remote'] as const

// Keep a comparison bounded even for a multi-megabyte page. A short lookahead
// realigns nearby insertions/deletions; the original texts remain available.
const lines=computed(()=>{
  const {local,remote}=props.text
  if (local===remote) return {rows:[],long:false}
  if (local.length+remote.length>1_000_000) {
    // Don't create millions of line elements or force the browser to wrap a
    // 16 MiB document just because the user asked where the edits start.
    let i=0,line=1,start=0
    while (local[i]===remote[i]) {
      if (local[i]==='\n') { line++; start=i+1 }
      i++
    }
    function excerpt(text:string) {
      const begin=Math.max(start,i-100)
      const end=text.indexOf('\n',i)
      const stop=end<0?text.length:end
      return (begin>start?'…':'')+text.slice(begin,Math.min(stop,i+200))+(stop>i+200?'…':'')
    }
    return {rows:[{local:0,remote:0}],long:true,first:line,left:[excerpt(local)],right:[excerpt(remote)]}
  }
  const left=local.split('\n'),right=remote.split('\n')
  const rows:{local?:number;remote?:number}[]=[]
  let i=0,j=0
  while (i<left.length || j<right.length) {
    if (left[i]===right[j]) { i++; j++; continue }
    if (rows.length===80) return {rows,long:true,left,right}
    let skip:Side|undefined
    for (let n=1;n<=20 && i<left.length && j<right.length;n++) {
      if (left[i+n]===right[j]) { skip='local'; break }
      if (right[j+n]===left[i]) { skip='remote'; break }
    }
    rows.push({
      local:skip!=='remote' && i<left.length ? i++ : undefined,
      remote:skip!=='local' && j<right.length ? j++ : undefined,
    })
  }
  return {rows,long:false,left,right}
})

async function copy(side:Side) {
  try {
    await navigator.clipboard.writeText(props.text[side])
    feedback.value='已复制'+titles[side]+'正文'
  } catch {
    full.value=true
    feedback.value='无法写入剪贴板，请选中下方正文手动复制。'
  }
}
</script>

<template>
  <div class="diff">
    <div class="pair">
      <button v-for="side in sides" :key="side" :disabled="!text[side]" @click="copy(side)"><Copy/>复制{{ titles[side] }}正文</button>
    </div>
    <div v-if="full" class="pair">
      <textarea v-for="side in sides" :key="side" :aria-label="titles[side]+'正文'" :value="text[side]" placeholder="无正文" readonly></textarea>
    </div>
    <div v-else-if="lines.rows.length" class="rows">
      <div class="pair" v-for="(row,n) in lines.rows" :key="n">
        <div v-if="row.local!==undefined"><span>{{ lines.first ?? row.local+1 }}</span>{{ lines.left?.[row.local] }}</div><div v-else></div>
        <div v-if="row.remote!==undefined"><span>{{ lines.first ?? row.remote+1 }}</span>{{ lines.right?.[row.remote] }}</div><div v-else></div>
      </div>
    </div>
    <div class="foot">
      <span role="status">
        <template v-if="feedback">{{ feedback }}</template>
        <template v-else-if="full">只读正文</template>
        <template v-else-if="lines.first">长文仅预览首处差异</template>
        <template v-else-if="!lines.rows.length">两份正文相同</template>
        <template v-else>{{ lines.long?'前 80 处差异':'仅显示差异行' }}</template>
      </span>
      <button v-if="lines.rows.length" @click="full=!full">{{ full?'返回差异':'查看完整正文' }}</button>
    </div>
  </div>
</template>

<style scoped>
.diff { border:1px solid var(--mc-line); border-radius:8px; background:white; padding:5px; margin-top:8px }
.pair { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); gap:6px }
button { font-size:12px; color:var(--mc-accent); height:27px }
textarea { resize:vertical; height:22vh; border:1px solid var(--mc-line); color:var(--mc-ink); padding:7px }
.rows { max-height:27vh; overflow:auto }
.rows,.pair textarea { font:13px/1.6 var(--mono) }
.rows .pair { border-top:1px solid white }
.rows .pair div { white-space:pre-wrap; padding:3px 6px; background:#fff0e6 }
.rows .pair div+div { background:#e8f7ec }
.rows .pair div:empty { background:#f4f4f4 }
.rows span { color:var(--mc-muted); margin-right:8px; user-select:none }
.foot { display:flex; justify-content:space-between; align-items:center; min-height:26px; font-size:12px; color:var(--mc-muted); padding-inline:6px }
</style>
