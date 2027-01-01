<script setup lang="ts">
import {nextTick,ref,shallowRef,watch} from 'vue'
import {undoDepth,redoDepth} from '@codemirror/commands'
import {Bold,ChevronRight,Clipboard,Code,Copy,Italic,Link2,Network,Redo2,Scissors,Trash2,Undo2} from '@lucide/vue'
import type {ClipboardAction,NoteEditor,Tool} from '../editor'

const props=defineProps<{editor:NoteEditor}>()
const emit=defineEmits<{
  image:[];reference:[];cite:[];collect:[];backlinks:[];warn:[message:string]
}>()
const root=ref<HTMLDivElement>()
const snapshot=shallowRef<NoteEditor['view']['state']>()
const panel=ref<'段落'|'插入'>()
const leftward=ref(false)
const groups=['段落','插入'] as const
const inline:[Tool,string,typeof Bold][]=[
  ['bold','加粗',Bold],['italic','斜体',Italic],['code','行内代码',Code],['link','链接',Link2],
]
const paragraphs:[Tool,string][]=[
  ['body','正文'],['h1','一级标题'],['h2','二级标题'],['h3','三级标题'],['quote','引用块'],['list','列表'],
]
const insert:[Tool,string][]=[['block','代码块'],['math','公式'],['table','表格']]
type Command=Tool|ClipboardAction|'image'|'reference'|'cite'|'collect'|'backlinks'

function dismiss(){
  root.value?.hidePopover()
  panel.value=undefined
  snapshot.value=undefined
}
watch(()=>props.editor,dismiss)
async function open(event:MouseEvent){
  const {view}=props.editor
  if(view.compositionStarted||!(event.target as Element).closest('.cm-scroller'))return
  event.preventDefault()
  const keyboard=event.button!==2
  const caret=keyboard?view.coordsAtPos(view.state.selection.main.head):null
  const x=caret?.left??event.clientX,y=caret?.bottom??event.clientY
  if(!keyboard&&view.state.selection.main.empty){
    const pos=view.posAtCoords({x,y},false)
    view.dispatch({selection:{anchor:pos}})
  }
  view.focus()
  panel.value=undefined
  snapshot.value=view.state
  await nextTick()
  const el=root.value
  if(!el||!snapshot.value)return
  el.showPopover()
  const rect=el.getBoundingClientRect()
  const left=Math.max(6,Math.min(x,innerWidth-rect.width-6))
  leftward.value=left+rect.width+180>innerWidth
  el.style.left=left+'px'
  el.style.top=Math.max(6,Math.min(y,innerHeight-rect.height-6))+'px'
  if(keyboard)el.querySelector<HTMLButtonElement>('button:enabled')?.focus()
}
function choose(action:Command){
  const before=snapshot.value
  const {view}=props.editor
  dismiss()
  if(!before||view.compositionStarted||before.doc!==view.state.doc||
    before.readOnly!==view.state.readOnly||!view.state.selection.eq(before.selection)){
    emit('warn','文章或选区已变化，请重新选择原文。')
    return
  }
  switch(action){
    case 'image':emit('image');break
    case 'reference':emit('reference');break
    case 'collect':emit('collect');break
    case 'cite':emit('cite');break
    case 'backlinks':emit('backlinks');break
    case 'copy':case 'cut':case 'delete':case 'paste':void props.editor.clipboard(action);break
    default:props.editor.run(action)
  }
}
function key(event:KeyboardEvent){
  const el=root.value!
  const target=event.target as HTMLElement
  const sub=target.closest('.submenu')
  const group=target.getAttribute('data-panel')
  if(event.key==='Escape'||event.key==='ArrowLeft'&&panel.value){
    if(panel.value){
      el.querySelector<HTMLButtonElement>('[data-panel="'+panel.value+'"]')?.focus()
      panel.value=undefined
    }else{
      dismiss()
      props.editor.focus()
    }
  }else if(event.key==='ArrowRight'&&group){
    target.click()
    void nextTick(()=>el.querySelector<HTMLButtonElement>('.submenu button')?.focus())
  }else if(event.key==='ArrowDown'||event.key==='ArrowUp'){
    const items=Array.from((sub??el).querySelectorAll<HTMLButtonElement>('button:enabled'))
      .filter(b=>sub||!b.closest('.submenu'))
    const index=items.indexOf(target as HTMLButtonElement)
    items[(index+(event.key==='ArrowDown'?1:-1)+items.length)%items.length]?.focus()
  }else return
  event.preventDefault()
  event.stopPropagation()
}
defineExpose({open,dismiss})
</script>

<template>
  <div ref="root" popover="auto" class="editor-menu" :class="{leftward}" role="group" aria-label="正文菜单"
    @keydown="key" @mousedown.prevent @contextmenu.prevent @toggle="!root?.matches(':popover-open')&&dismiss()">
    <template v-if="snapshot">
      <div class="icons" @mouseenter="panel=undefined">
        <button v-if="!snapshot.readOnly" aria-label="剪切" title="剪切 (Ctrl+X)" :disabled="snapshot.selection.main.empty" @click="choose('cut')"><Scissors/></button>
        <button aria-label="复制" title="复制 (Ctrl+C)" :disabled="snapshot.selection.main.empty" @click="choose('copy')"><Copy/></button>
        <template v-if="!snapshot.readOnly">
          <button aria-label="粘贴" title="粘贴 (Ctrl+V)" @click="choose('paste')"><Clipboard/></button>
          <button aria-label="删除" title="删除选区" :disabled="snapshot.selection.main.empty" @click="choose('delete')"><Trash2/></button>
          <button aria-label="撤销" title="撤销 (Ctrl+Z)" :disabled="!undoDepth(snapshot)" @click="choose('undo')"><Undo2/></button>
          <button aria-label="重做" title="重做 (Ctrl+Shift+Z)" :disabled="!redoDepth(snapshot)" @click="choose('redo')"><Redo2/></button>
        </template>
      </div>
      <template v-if="!snapshot.readOnly">
        <div class="icons inline" @mouseenter="panel=undefined">
          <button v-for="[action,label,icon] in inline" :key="action" :aria-label="label" :title="label" @click="choose(action)"><component :is="icon"/></button>
        </div>
        <div v-for="name in groups" :key="name" class="branch" @mouseenter="panel=name">
          <button :data-panel="name" :aria-expanded="panel===name" @click="panel=name">{{name}}<ChevronRight/></button>
          <div v-if="panel===name" class="submenu" role="group" :aria-label="name">
            <button v-for="[action,label] in name==='段落'?paragraphs:insert" :key="action" @click="choose(action)">{{label}}</button>
            <template v-if="name==='插入'">
              <button @click="choose('image')">插入图片</button>
              <button aria-label="插入文章链接" @click="choose('reference')">文章链接<kbd>Ctrl+K</kbd></button>
            </template>
          </div>
        </div>
        <div class="knowledge-actions" @mouseenter="panel=undefined">
          <button class="collect" @click="choose('collect')">{{snapshot.selection.main.empty?'整篇收为知识点':'收为知识点'}}<Network/></button>
          <button aria-label="引用知识点" @click="choose('cite')">引用知识点<kbd>Ctrl+Alt+K</kbd></button>
        </div>
      </template>
      <button @mouseenter="panel=undefined" @click="choose('backlinks')">反向链接</button>
      <button aria-label="查找" @mouseenter="panel=undefined" @click="choose('find')">查找<kbd>Ctrl+F</kbd></button>
    </template>
  </div>
</template>

<style scoped>
.editor-menu,.submenu {
  position:fixed;inset:auto;margin:0;overflow:visible;padding:6px;width:236px;
  border:1px solid var(--line);border-radius:10px;background:var(--mc-paper);color:var(--ink);
  box-shadow:0 6px 24px #123a3126;font-size:13px;user-select:none
}
.editor-menu button {height:31px;width:100%;justify-content:space-between;border-radius:5px;padding:0 10px}
.editor-menu .icons {display:flex;gap:3px;padding:1px 0 5px;margin-bottom:4px;border-bottom:1px solid var(--line)}
.icons button {flex:1;justify-content:center;padding:0}
.icons svg,.collect svg {width:16px;height:16px}
.icons button:disabled {opacity:.36}
.editor-menu .inline {padding-inline:5px}
.branch {position:relative}
.branch>button[aria-expanded=true] {background:var(--pale)}
.submenu {position:absolute;left:calc(100% - 1px);top:-20px;width:166px}
.leftward .submenu {left:auto;right:calc(100% - 1px)}
.knowledge-actions {border-top:1px solid var(--line);padding-top:4px;margin-top:4px}
.collect {color:var(--accent);font-weight:600}
kbd {font:11px var(--mono);color:var(--muted)}
</style>
