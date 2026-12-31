<script setup lang="ts">
import {computed,ref} from 'vue'
import Modal from './Modal.vue'
import type {FileAction} from './FileTree.vue'
import {child,parent,type Library,type Operation,errorMessage} from './api'
const props=defineProps<{
  library:Library;kind:Exclude<FileAction,'search'>;path:string;suggestion?:string
  moveSaves:string[];execute:(op:Operation,approvedSaves:readonly string[])=>Promise<void>
}>()
const emit=defineEmits<{close:[]}>()
const {kind,path}=props
const generation=props.library.generation
const labels={file:'新建文章',folder:'新建目录',rename:'重命名',move:'移动到',copy:'复制文章',recycle:'移入回收站'}
const create=kind==='file'||kind==='folder'
const isDir=create?kind==='folder':!!props.library.entries.find(e=>e.path===path)?.dir
const original=path.split('/').at(-1)??''
const stem=isDir?original:original.replace(/\.md$/i,'')
const name=ref(create?props.suggestion??'':kind==='copy'?stem+' - 副本':stem)
const dest=ref(create?path:parent(path))
const dirs=computed(()=>props.library.entries.filter(e=>e.dir&&(create||e.path!==path&&!e.path.startsWith(path+'/'))))
const withImages=ref(false)
const busy=ref(false),error=ref('')
const button=computed(()=>{
  if(busy.value)return '处理中…'
  if(props.moveSaves.length)return kind==='rename'?'保存并重命名':'保存并移动'
  return kind==='recycle'?'移入回收站':create?'创建':'确定'
})
async function submit(){
  if(busy.value)return
  const trimmed=name.value.trim()
  if(kind!=='recycle'&&(!trimmed||/[\\/]/.test(trimmed))){error.value='请填写有效名称，不包含路径分隔符';return}
  const to=child(dest.value,isDir?trimmed:trimmed.replace(/\.md$/i,'')+'.md')
  if(!create && kind!=='recycle' && to===path){error.value='请选择新位置或输入新名称';return}
  busy.value=true
  try{
    await props.execute(kind==='recycle'?{action:'recycle',path,dir:isDir,generation,assets:withImages.value}
      :create?{action:'create',path:to,dir:isDir}
      :{action:kind==='copy'?'copy':'move',path,to},props.moveSaves)
    emit('close')
  }catch(e){error.value=errorMessage(e)}finally{busy.value=false}
}
</script>
<template>
  <Modal :title="labels[kind]" :busy="busy" @close="emit('close')">
    <form @submit.prevent="submit">
      <p v-if="!create">{{path}}</p>
      <template v-if="kind==='recycle'">
        <p v-if="isDir">整个目录及其子目录、图片和其他文件都会移入 Windows 回收站。</p>
        <template v-else>
          <p>文章会移入 Windows 回收站，其他文章引用它的链接将保留。</p>
          <label><input type="checkbox" v-model="withImages"> 同时回收 {{stem}}.assets（若存在）</label>
        </template>
      </template>
      <template v-else>
        <template v-if="kind!=='rename'">
          <label for="destination">所在目录</label>
          <select v-model="dest" id="destination"><option value="">根目录</option>
            <option v-for="d in dirs" :key="d.path" :value="d.path">{{d.path}}</option>
          </select>
        </template>
        <label for="filename">{{isDir?'目录名称':'文章名称'}}</label>
        <input id="filename" v-model="name" autofocus autocomplete="off" :placeholder="isDir?'例如：计算数学':'例如：精度与舍入'" @focus="($event.target as HTMLInputElement).select()">
        <small v-if="kind==='copy'">复制已保存的正文及配套图片，不改变其他文章的入链。</small>
        <small v-else-if="!create">将一并维护配套资源和能确定目标的已保存链接。</small>
        <template v-if="moveSaves.length">
          <p>为保留相对链接的目标，先在原位置保存以下文章。其他标签不会保存。</p>
          <p v-for="item in moveSaves" :key="item">{{item}}</p>
        </template>
      </template>
      <div role="alert" v-if="error">{{error}}</div>
      <div class="row">
        <button type="button" :disabled="busy" @click="emit('close')">取消</button>
        <button :class="kind==='recycle'?'danger':'primary'" :disabled="busy">{{button}}</button>
      </div>
    </form>
  </Modal>
</template>
