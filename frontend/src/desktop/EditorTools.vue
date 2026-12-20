<script setup lang="ts">
import { QMenu } from 'quasar'
import {
  Bold, Braces, ChevronDown, Copy, FilePlus2, Heading1, Heading2, ImagePlus, Italic, Link2,
  List, ListTree, Network, Plus, Quote, Redo2, Search, Sigma, Table2, Undo2,
} from '@lucide/vue'
import type { Tool } from '../editor'

defineProps<{treeBlocked:boolean; hasSelection?:boolean}>()
defineEmits<{run:[tool:Tool]; image:[]; reference:[]; cite:[]; collect:[]; child:[]; copy:[]; backlinks:[]}>()

type Command = [Tool, string, typeof Bold]
const format:Command[] = [
  ['h1','一级标题',Heading1], ['h2','二级标题',Heading2], ['bold','加粗',Bold],
  ['italic','斜体',Italic],
]
const secondary:Command[] = [['quote','引用块',Quote], ['list','列表',List]]
const insert:Command[] = [['block','代码块',Braces], ['math','公式',Sigma], ['table','表格',Table2]]
</script>

<template>
  <div class="tools" role="group" aria-label="编辑工具">
    <button class="icon" aria-label="撤销" title="撤销 (Ctrl+Z)" @click="$emit('run','undo')"><Undo2/></button>
    <button class="icon" aria-label="重做" title="重做 (Ctrl+Shift+Z)" @click="$emit('run','redo')"><Redo2/></button>
    <span class="split"></span>
    <button v-for="[tool,label,icon] in format" :key="tool" class="icon" :title="label" :aria-label="label"
      @click="$emit('run',tool)"><component :is="icon"/></button>
    <button v-for="[tool,label,icon] in secondary" :key="tool" class="icon blocks" :title="label" :aria-label="label"
      @click="$emit('run',tool)"><component :is="icon"/></button>
    <span class="split"></span>
    <div class="blocks">
      <button v-for="[tool,label,icon] in insert" :key="tool" class="icon" :title="label" :aria-label="label"
        @click="$emit('run',tool)"><component :is="icon"/></button>
      <button class="icon" aria-label="插入图片" title="插入图片" @click="$emit('image')"><ImagePlus/></button>
    </div>
    <button class="compact" aria-haspopup="true">
      <Plus/>插入<ChevronDown/>
      <QMenu auto-close no-refocus :offset="[0,4]">
        <div class="insert-menu">
          <button v-for="[tool,label,icon] in [...secondary,...insert]" :key="tool" @click="$emit('run',tool)">
            <component :is="icon"/>{{ label }}
          </button>
          <button @click="$emit('image')"><ImagePlus/>插入图片</button>
        </div>
      </QMenu>
    </button>
    <span class="split"></span>
    <button class="icon" aria-label="插入引用" title="页面链接或嵌入（输入 [[）" @click="$emit('reference')"><Link2/></button>
    <button class="reference" aria-label="引用知识" title="引用知识 (Ctrl+Alt+K)" @click="$emit('cite')">引用知识</button>
    <button class="collect" aria-label="收为知识点" :title="hasSelection ? '将选中内容收为知识点' : '将整页收为知识点'" @click="$emit('collect')">
      <Network/><span>收为知识点</span>
    </button>
    <button class="icon" aria-label="新建子页面并插入链接" title="新建子页面并插入链接" :disabled="treeBlocked"
      @click="$emit('child')"><FilePlus2/></button>
    <button class="icon" aria-label="复制引用" title="复制引用" @click="$emit('copy')"><Copy/></button>
    <button class="icon" aria-label="反向链接" title="反向链接" @click="$emit('backlinks')"><ListTree/></button>
    <button class="icon find" aria-label="查找" title="查找 (Ctrl+F)" @click="$emit('run','find')"><Search/></button>
  </div>
</template>

<style scoped>
.tools {
  height:41px; justify-content:flex-start; border-bottom:1px solid var(--line);
  padding:0 max(12px, (100% - 790px)/2); gap:3px; font-size:13px; overflow:visible;
}
.tools button { height:30px; flex:none }
.tools button.icon:hover:not(:disabled) { color:var(--accent); background:var(--pale) }
.tools button.icon { width:30px; color:var(--muted) }
.tools .icon svg { width:17px; height:17px }
.tools .split { background:var(--line); margin-inline:5px }
.tools .reference { color:var(--mc-citation); background:#f7ebe4; padding-inline:9px; font-weight:600 }
.tools .reference:hover { background:#f4dfd5; color:#932e20 }
.tools .collect { color:var(--accent); background:var(--pale); padding-inline:9px; font-weight:600 }
.tools .collect:hover { background:#cbe7dc; color:#0d584f }
.tools .find { margin-left:auto }
.blocks { display:flex; gap:inherit }
.compact { display:none; padding-inline:7px; gap:4px }
.insert-menu { display:grid; min-width:126px; padding:5px }
.insert-menu button { justify-content:flex-start; gap:10px; font-size:13px }
@container (max-width:785px) {
  .tools { padding-inline:10px; gap:1px }
  .tools .split { margin-inline:3px }
  .tools .collect { padding-inline:6px }
  .tools .collect span { display:none }
  .tools .blocks { display:none }
  .compact { display:inline-flex }
}
</style>
