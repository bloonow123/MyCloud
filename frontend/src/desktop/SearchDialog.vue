<script setup lang="ts">
import {computed,nextTick,ref,shallowRef,watch} from 'vue'
import {FileText,Folder,Diamond,ChevronDown,ChevronRight,Search} from '@lucide/vue'
import Modal from './Modal.vue'
import {call,title,errorMessage,type Place,type Library,type Point} from './api'

export type SearchKind='quick'|'full'|'article'|'point'
const props=defineProps<{library:Library;points:Point[];kind:SearchKind;scope:string}>()
const emit=defineEmits<{close:[];open:[at:Place];folder:[path:string];insert:[path:string,name?:string]}>()
const pick=props.kind==='article'||props.kind==='point'
const full=ref(props.kind==='full')
const caption=computed(()=>pick?(props.kind==='article'?'插入文章链接':'引用知识点'):full.value?'全文搜索':'快速打开')
const term=ref(''),dir=ref(props.scope),selected=ref(0),limit=ref(100)
const list=ref<HTMLElement>()
type Item={path:string;dir:boolean;name?:string;line?:number;version?:string|null}
const choices=computed(()=>{
  const q=term.value
  const result:Item[]=[]
  if(props.kind!=='point')for(const e of props.library.entries){
    if((!pick||!e.dir)&&e.path.includes(q))result.push(e)
  }
  if(props.kind!=='article')for(const p of props.points){
    if(p.name.includes(q)||p.path.includes(q))result.push({...p,dir:false})
  }
  return result
})
function choose(item:Item){
  if(pick)emit('insert',item.path,item.name)
  else if(item.dir)emit('folder',item.path)
  else emit('open',{path:item.path,line:item.line,version:item.version??undefined})
}
function arrow(d:number){
  if(full.value)return
  selected.value=Math.max(0,Math.min(choices.value.length-1,selected.value+d))
  limit.value=Math.max(limit.value,selected.value+1)
  void nextTick(()=>list.value?.querySelector('.chosen')?.scrollIntoView({block:'nearest'}))
}
type Group={path:string;version:string;count:number}
type Match={line:number;column:number;before:string;after:string}
type Results={groups:Group[];files:number;total:number}
const result=shallowRef<Results>()
const matches=ref(new Map<string,Match[]>())
const loading=ref(false),error=ref('')
let request=0
async function find(append=false){
  if(!full.value||!term.value||!props.library.generation)return
  const id=++request
  loading.value=true
  error.value=''
  const prev=append?result.value?.groups??[]:[]
  try{
    const data=await call<Results>(props.library.session,'search_library',{query:term.value,scope:dir.value,offset:prev.length})
    if(id!==request)return
    result.value={...data,groups:[...prev,...data.groups]}
  }catch(e){if(id===request)error.value=errorMessage(e)}
  finally{if(id===request)loading.value=false}
}
watch([term,dir,full,()=>props.library.generation],(_,__,onCleanup)=>{
  request++
  selected.value=0;limit.value=100;result.value=undefined;matches.value.clear();error.value='';loading.value=false
  if(list.value)list.value.scrollTop=0
  if(full.value && term.value){
    const timer=setTimeout(()=>void find(),120)
    onCleanup(()=>clearTimeout(timer))
  }
})
async function expand(group:Group,append=false){
  const id=request,old=matches.value.get(group.path)
  if(old&&!append){matches.value.delete(group.path);return}
  try{
    const data=await call<Match[]>(props.library.session,'search_hits',{path:group.path,version:group.version,query:term.value,offset:old?.length??0})
    if(request===id&&old===matches.value.get(group.path))matches.value.set(group.path,[...(old??[]),...data])
  }catch(e){if(id===request)error.value=errorMessage(e)}
}
function enter(){
  if(full.value){
    if(result.value?.groups.length)void expand(result.value.groups[0])
    else void find()
  }else if(choices.value[selected.value])choose(choices.value[selected.value])
}
</script>
<template>
  <Modal :title="caption" wide @close="emit('close')">
    <div class="search-bar">
      <Search/>
      <input autofocus v-model="term" :aria-label="caption" :placeholder="full?'在已保存的 Markdown 源码中查找':kind==='point'?'知识点名称或文章路径':'文章名、目录路径或知识点'"
        @keydown.down.prevent="arrow(1)" @keydown.up.prevent="arrow(-1)" @keydown.enter.prevent="!$event.isComposing&&enter()">
      <button v-if="!pick" @click="full=!full">{{full?'快速打开':'全文搜索'}}</button>
    </div>
    <div class="scope" v-if="full">
      <select v-model="dir" aria-label="搜索范围"><option value="">整个知识库</option>
        <option v-for="e in library.entries.filter(e=>e.dir)" :key="e.path" :value="e.path">{{e.path}}</option>
      </select>
      <small v-if="result">{{result.files}} 篇文章 · {{result.total}} 处匹配</small>
      <small v-else>{{loading?'检索中…':'区分大小写 · 字面匹配'}}</small>
    </div>
    <p v-if="!library.generation">正在建立索引，知识点和全文结果稍后可用。</p>
    <small v-else-if="library.errors.length">有 {{library.errors.length}} 个项目未能索引，结果可能不完整。</small>
    <div v-if="error" role="alert">{{error}}</div>
    <div ref="list" class="results">
      <template v-if="!full">
        <button v-for="(item,i) in choices.slice(0,limit)" :key="i" :class="{chosen:i===selected}" @click="choose(item)">
          <component :is="item.dir?Folder:item.name?Diamond:FileText"/>
          <b>{{item.name||title(item.path)}}</b><small>{{item.path}}</small>
        </button>
        <button v-if="limit<choices.length" @click="limit+=100">显示更多</button>
        <p v-if="!choices.length">没有匹配项</p>
      </template>
      <template v-else-if="result">
        <template v-for="g in result.groups" :key="g.path">
          <button class="group" :aria-expanded="matches.has(g.path)" @click="expand(g)">
            <component :is="matches.has(g.path)?ChevronDown:ChevronRight"/><b>{{g.path}}</b><small>{{g.count}}</small>
          </button>
          <button class="match" v-for="m in matches.get(g.path)" :key="m.line+':'+m.column"
            @click="emit('open',{path:g.path,version:g.version,line:m.line,column:m.column,length:term.length})">
            <small>{{m.line}}</small><span>{{m.before}}<mark>{{term}}</mark>{{m.after}}</span>
          </button>
          <button v-if="matches.has(g.path)&&matches.get(g.path)!.length<g.count" @click="expand(g,true)">更多匹配…</button>
        </template>
        <button v-if="result.groups.length<result.files" :disabled="loading" @click="find(true)">更多文章…</button>
        <p v-if="!result.total">没有匹配项</p>
      </template>
    </div>
  </Modal>
</template>
<style scoped>
.search-bar,.scope {display:flex;align-items:center;gap:10px}
.search-bar svg {flex:none;color:var(--accent)}
.search-bar button {background:var(--sidebar);color:var(--accent)}
.scope {margin-top:10px;justify-content:space-between}
.scope select {max-width:62%;font-size:13px}
.results {max-height:53vh;overflow:auto;margin-top:14px}
.results button {display:flex;width:100%;text-align:left;justify-content:flex-start;gap:10px;height:36px}
.results button.chosen {background:var(--pale);color:var(--accent)}
.results b {font-weight:500;min-width:0;overflow:hidden;text-overflow:ellipsis}
.results small {min-width:0;overflow:hidden;text-overflow:ellipsis;margin-left:auto}
.match {padding-left:28px;font-size:13px}
.match small {flex:none;width:45px;margin:0;font-variant-numeric:tabular-nums}
.match span {overflow:hidden;text-overflow:ellipsis;white-space:pre}
mark {background:#ffe59a;border-radius:2px}
.results p {text-align:center;margin:34px 0}
</style>
