<script setup lang="ts">
import {computed,ref,shallowRef,watch} from 'vue'
import {ArrowLeft,ExternalLink} from '@lucide/vue'
import Modal from './Modal.vue'
import {call,errorMessage,type Library,type Point,type Occurrence,type Place,type Operation} from './api'
const props=defineProps<{library:Library;path?:string;points:Point[];execute:(action:Operation)=>Promise<void>}>()
const emit=defineEmits<{close:[];open:[at:Place]}>()
const items=shallowRef<Occurrence[]>([])
const error=ref(''),busy=ref(false),selected=shallowRef<Occurrence>()
const target=ref(''),name=ref('')
const title=computed(()=>selected.value?'批量修复引用':props.path?'反向链接':'检查链接与标记')
const affected=computed(()=>items.value.filter(i=>i.target===selected.value?.target&&i.point===selected.value?.point&&i.image===selected.value?.image))
let serial=0
let generation=0
watch(()=>props.library,async lib=>{
  const n=++serial
  if(selected.value) {selected.value=undefined;error.value='目录内容已更新，请重新选择修复目标。'}
  try{
    const result=await call<Occurrence[]>(lib.session,props.path?'backlinks':'diagnostics',props.path?{path:props.path}:{})
    if(n===serial){items.value=result;generation=lib.generation}
  }catch(e){if(n===serial)error.value=errorMessage(e)}
},{immediate:true})
function choose(i:Occurrence){
  selected.value=i
  target.value='';name.value='';error.value=''
}
async function repair(){
  const i=selected.value
  if(!i||!target.value||busy.value)return
  busy.value=true
  try{
    await props.execute({action:'repair',generation,from:i.target,point:i.point,to:target.value,replacement:name.value||null,image:i.image})
    emit('close')
  }catch(e){error.value=errorMessage(e)}finally{busy.value=false}
}
</script>
<template>
  <Modal :title="title" :busy="busy" wide @close="emit('close')">
    <p v-if="path">引用「{{path}}」的已保存文章</p>
    <template v-else-if="selected">
      <button @click="selected=undefined;error=''" :disabled="busy"><ArrowLeft/>返回检查结果</button>
      <p>原目标：{{selected.target}}{{selected.point?' · '+selected.point:''}}<br>将尝试修复以下 {{affected.length}} 处已保存的引用。请核对新目标。</p>
      <label v-if="selected.image">替代图片（相对于知识库根目录的路径）<input v-model="target" placeholder="数学/文章.assets/示例.png"></label>
      <template v-else>
        <label>替代文章<select v-model="target" @change="name=''"><option value="">选择文章</option>
          <option v-for="e in library.entries.filter(e=>!e.dir&&e.version)" :key="e.path" :value="e.path">{{e.path}}</option>
        </select></label>
        <label v-if="selected.point">替代知识点<select v-model="name"><option value="">选择知识点</option>
          <option v-for="p in points.filter(p=>p.path===target)" :key="p.name">{{p.name}}</option>
        </select></label>
      </template>
    </template>
    <p v-else>检查已保存的 Markdown 文章，定位缺失的图片、文章、章节、知识点和异常标记。</p>
    <div v-if="error" role="alert">{{error}}</div>
    <div class="rows">
      <div v-for="msg in library.errors" :key="msg" role="alert">{{msg}}</div>
      <div v-for="(i,k) in selected?affected:items" :key="k" class="occurrence">
        <button class="where" :disabled="busy" @click="emit('open',{path:i.path,line:i.line,version:i.version})">
          <span>{{i.path}} : {{i.line}} <ExternalLink/></span>
          <small>{{i.message||i.origin||'文章链接'}}　{{i.alias}} {{i.target}}{{i.point?' · '+i.point:''}}</small>
        </button>
        <button v-if="!path&&!selected&&i.repairable" @click="choose(i)">修复…</button>
      </div>
    </div>
    <p v-if="!items.length&&!error">{{path?'尚无文章引用此处。':'未在已索引文章中发现问题。'}}</p>
    <div v-if="selected" class="row">
      <button class="primary" :disabled="busy||!affected.length||!target||!!selected.point&&!name" @click="repair">确认修复 {{affected.length}} 处</button>
    </div>
  </Modal>
</template>
<style scoped>
.rows {max-height:43vh;overflow:auto;margin-top:14px}
.occurrence {display:flex;align-items:center;gap:10px;border-bottom:1px solid var(--line)}
.where {display:grid;flex:1;min-width:0;justify-content:stretch;height:auto;text-align:left;padding:10px;gap:5px}
.where svg {height:13px}
.where span,.where small {white-space:normal;overflow-wrap:anywhere}
.where span {color:var(--accent)}
</style>
