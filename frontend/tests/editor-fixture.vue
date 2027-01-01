<script setup>
import { ref, shallowRef, onMounted, nextTick, watch } from 'vue'
import 'quasar/dist/quasar.css'
import 'katex/dist/katex.min.css'
import '../src/style.css'
import '../src/desktop/theme.css'
import { createEditor } from '../src/editor'
import EditorMenu from '../src/desktop/EditorMenu.vue'
import TypographyDialog from '../src/desktop/TypographyDialog.vue'
import { loadTypography, typographyStyle } from '../src/desktop/typography'

const typography=ref(loadTypography()), settings=ref(false)
const menu=ref(),host=ref(), line=ref(1), status=ref(''), active=ref('a'), mode=ref('live')
const all={}, modes={a:'live',b:'live'}, editor=shallowRef()
const labels={live:'即时编辑',raw:'源码',read:'阅读'}
const structure=window.structure={}
window.warnings=[]
window.urls=[]
window.images=[]
window.pasteFrom=async(_from,text)=>text.replace('甲.assets','乙.assets')

function changed(view) {
  if (view!==editor.value?.view) return
  line.value=view.state.doc.lineAt(view.state.selection.main.head).number
  status.value=editor.value.isDirty()?'未保存':'已保存'
}
function tab(id) {
  for (const key in all) all[key].view.dom.hidden=key!==id
  editor.value=window.note=all[id]
  active.value=id
  mode.value=modes[id]
  changed(editor.value.view)
  editor.value.measure(typography.value.paragraphGap)
  editor.value.focus()
}
function closeSettings() {
  settings.value=false
  // Match Desktop.closeModal: restore the CodeMirror selection, not just DOM focus.
  void nextTick(()=>editor.value.focus())
}
async function save() {
  const e=editor.value
  const text=e.text()
  status.value='保存中'
  await window.saveText(active.value,text)
  e.markSaved(text)
  changed(e.view)
}
onMounted(async()=>{
  const notes=await window.openNotes()
  for (const id in notes) {
    const path=id==='a'?'甲.md':'乙.md'
    all[id]=createEditor(host.value,{
      text:notes[id].text,path:()=>path,library:'test',gap:typography.value.paragraphGap,changed,
      structure:(headings,points)=>{structure[id]={headings,points}},
      modeChanged:m=>{modes[id]=mode.value=m},
      warn:m=>window.warnings.push(m),
      openLink:url=>window.urls.push(url),
      preview:async url=>'指向 '+url+' 的 $x$',
      readImage:async url=>{
        window.images.push(url)
        if (url.endsWith('.bmp')) return 'data:image/bmp;base64,Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=='
        return 'data:image/png;base64,'+window.pixel
      },
      writeImage:file=>window.insertImage(file.name),
      pasteFrom:(from,text)=>window.pasteFrom(from,text),
    })
  }
  tab('a')
  window.addEventListener('keydown',ev=>{
    if (!ev.ctrlKey || ev.defaultPrevented) return
    if (ev.key==='s') { ev.preventDefault(); void save() }
    if (ev.key===',') { ev.preventDefault(); settings.value=true }
  })
})
watch(typography,v=>{for (const e of Object.values(all)) e.measure(v.paragraphGap)},{flush:'post'})
</script>

<template>
  <main :style="typographyStyle(typography)" style="height:100vh">
    <header>
      <button v-for="(name,id) in {a:'甲',b:'乙'}" :key="id" role="tab" :aria-selected="active===id" @click="tab(id)">{{name}}</button>
      <button v-for="(label,m) in labels" :key="m" @click="editor.setMode(m)">{{label}}</button>
      <button @click="settings=true">排版设置</button>
      <button @click="save">保存</button>
    </header>
    <EditorMenu v-if="editor" ref="menu" :editor="editor" />
    <div class="paper"><div ref="host" class="editors replacing" @contextmenu="menu?.open($event)"></div></div>
    <footer><span class="stat">第 {{line}} 行</span><span class="status">{{status}}</span></footer>
    <TypographyDialog v-if="settings" v-model="typography" :source="mode==='raw'" :paper="host" @close="closeSettings"/>
  </main>
</template>
