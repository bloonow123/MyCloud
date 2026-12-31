import {computed, nextTick, shallowReactive, shallowRef, ref, watch, type Ref} from 'vue'
import {createEditor, type NoteEditor, type Mode, type Heading, type LocalPoint} from '../editor'
import {call, errorMessage, type Library, type Place, type Disk, type Saved, type Location} from './api'
import type {Typography} from './typography'

export interface Tab {
  path:string; version:string; editor:NoteEditor; dirty:boolean; writing:boolean
  other:''|'changed'|'missing'|'unreadable'; mode:Mode; error:string
  headings:Heading[]; points:LocalPoint[]; line:number; column:number; selected:boolean
}
type Conflict={tab:Tab;disk:Disk|null;local:string}

function imageData(file:File){
  return new Promise<string>((resolve,reject)=>{
    const reader=new FileReader()
    reader.onerror=()=>reject(new Error('无法读取所选图片'))
    reader.onload=()=>resolve(String(reader.result).split(',')[1])
    reader.readAsDataURL(file)
  })
}

export function useDocuments(host:Ref<HTMLElement|undefined>, library:Ref<Library|undefined>, typography:Ref<Typography>,
  warn:(message:string)=>void, pick:()=>void, navigate:(target:Place)=>void, reveal:(folder:string)=>void){
  const tabs=shallowReactive<Tab[]>([])
  const active=shallowRef<Tab>()
  const dirty=computed(()=>tabs.filter(t=>t.dirty))
  const saving=computed(()=>tabs.some(t=>t.writing))
  const conflict=shallowRef<Conflict>()
  const opening=ref(false)
  let motion=0

  function measure(){
    const tab=active.value
    if(tab)tab.editor.measure(typography.value.paragraphGap)
  }
  watch(typography,()=>void nextTick(measure),{deep:true})
  async function focus(tab:Tab|undefined=active.value){
    active.value=tab
    for(const t of tabs)t.editor.view.dom.hidden=t!==tab
    await nextTick()
    if(!tab||active.value!==tab)return
    measure()
    tab.editor.focus()
    document.querySelector('.tabs .chosen')?.scrollIntoView({block:'nearest',inline:'nearest'})
  }
  function remove(tab:Tab){
    const index=tabs.indexOf(tab)
    if(index<0)return
    tabs.splice(index,1)
    tab.editor.destroy()
    if(active.value===tab){
      active.value=tabs[index]??tabs[index-1]
      if(active.value)void focus(active.value)
    }
  }
  function clear(){
    motion++;opening.value=false
    for(const tab of tabs)tab.editor.destroy()
    tabs.splice(0)
    active.value=conflict.value=undefined
  }

  function attach(session:string,path:string,disk:Disk){
    const tab=shallowReactive<Tab>({
      path,version:disk.version,editor:undefined!,dirty:false,writing:false,mode:'live',other:'',error:'',
      headings:[],points:[],line:1,column:1,selected:false,
    })
    const locate=(url:string)=>call<Location|{folder:string}>(session,'locate',{path:tab.path,url})
    tab.editor=createEditor(host.value!,{
      text:disk.text,path:()=>tab.path,library:session,gap:typography.value.paragraphGap,
      changed(view,textChanged){
        const selection=view.state.selection.main
        const line=view.state.doc.lineAt(selection.head)
        tab.selected=!selection.empty;tab.line=line.number;tab.column=selection.head-line.from+1
        if(textChanged&&tab.editor)tab.dirty=tab.editor.isDirty()
      },
      modeChanged:mode=>tab.mode=mode,
      structure(headings,points){tab.headings=headings;tab.points=points},
      preview:async url=>{
        const target=await locate(url)
        return 'folder' in target?'':target.excerpt
      },
      openLink:async url=>{
        try{
          if(/^https?:\/\//i.test(url)){
            await call<void>(session,'open_web',{url})
            return
          }
          const origin=tab.path
          const target=await locate(url)
          if(active.value!==tab||tab.path!==origin||library.value?.session!==session)return
          if('folder' in target)reveal(target.folder)
          else navigate(target)
        }catch(e){warn(errorMessage(e))}
      },
      readImage:url=>call<string>(session,'read_image',{path:tab.path,url}),
      writeImage:async file=>{
        const path=tab.path
        const data=await imageData(file)
        if(tab.path!==path||!tabs.includes(tab))throw new Error('文章已切换或移动，请重新插入')
        return call<string>(session,'write_image',{path,data})
      },
      pasteFrom:(source,text)=>call<string>(session,'paste_markdown',{source,path:tab.path,text}),
      pickReference:pick,warn,
    })
    tab.line=tab.editor.view.state.doc.lineAt(tab.editor.view.state.selection.main.head).number
    tabs.push(tab)
    return tab
  }

  async function open(target:Place){
    if(!library.value||!host.value)return
    const {session}=library.value
    const id=++motion
    opening.value=true
    try{
      let tab=tabs.find(t=>t.path===target.path)
      if(!tab){
        const disk=await call<Disk>(session,'read_article',{path:target.path})
        if(motion!==id||library.value?.session!==session)return
        tab=attach(session,target.path,disk)
      }
      await focus(tab)
      if(id!==motion||!target.line)return
      if(target.version && (tab.version!==target.version||tab.dirty)){
        warn('正文版本已变化，已打开文章但未使用旧位置。请在当前文章中查找。')
      }else tab.editor.jump(target.line,target.column,target.length)
    }catch(e){if(id===motion)warn(errorMessage(e))}
    finally{if(id===motion)opening.value=false}
  }
  function loaded(tab:Tab,disk:Disk){
    tab.editor.reload(disk.text)
    tab.version=disk.version
    tab.dirty=false
    tab.other='';tab.error=''
  }
  async function compare(tab:Tab){
    const path=tab.path
    try{
      const disk=await call<Disk>(library.value!.session,'read_article',{path})
      if(!tabs.includes(tab)||tab.path!==path)return
      if(disk.text===tab.editor.text()){
        tab.version=disk.version
        tab.editor.markSaved(disk.text)
        tab.dirty=false;tab.other='';tab.error=''
        return
      }
      conflict.value={tab,disk,local:tab.editor.text()}
    }catch(e){tab.error=errorMessage(e)}
  }
  const checkAfterSave=new Set<Tab>()
  async function reconcile(next:Library,media:boolean){
    if(!next.generation)return
    const entries=new Map(next.entries.map(e=>[e.path,e]))
    await Promise.all(tabs.map(async tab=>{
      if(media)tab.editor.refreshImages()
      if(tab.writing){checkAfterSave.add(tab);return}
      const {path,version}=tab
      const entry=entries.get(path)
      if(!entry?.version){
        tab.other=entry?'unreadable':'missing'
        return
      }
      if(entry.version===version){tab.other='';return}
      if(tab.dirty){tab.other='changed';return}
      try{
        const disk=await call<Disk>(next.session,'read_article',{path})
        if(library.value!==next||!tabs.includes(tab)||tab.path!==path||tab.writing||tab.version!==version)return
        if(tab.dirty)tab.other='changed'
        else loaded(tab,disk)
      }catch(e){tab.error=errorMessage(e)}
    }))
  }
  async function save(tab:Tab,base=tab.version,restore=false){
    if(tab.writing||!library.value)return false
    const session=library.value.session
    const text=tab.editor.text()
    const path=tab.path
    tab.writing=true;tab.error=''
    try{
      const result:Saved=restore?
        {status:'saved',version:await call<string>(session,'restore_article',{path,text})}:
        await call<Saved>(session,'save_article',{path,version:base,text})
      if(result.status==='conflict'){
        tab.other=result.disk?'changed':'missing'
        conflict.value={tab,disk:result.disk,local:tab.editor.text()}
        return false
      }
      tab.version=result.version
      tab.editor.markSaved(text)
      tab.dirty=tab.editor.isDirty()
      tab.other=''
    }catch(e){
      tab.error=errorMessage(e)
      warn(tab.error)
      return false
    }finally{
      // A watcher event may have arrived before the save response; the indexed
      // version may already be newer, so verify the file, not a stale snapshot.
      if(checkAfterSave.delete(tab)){
        try{
          const disk=await call<Disk>(session,'read_article',{path})
          if(tab.path===path&&tabs.includes(tab)&&disk.version!==tab.version){
            if(tab.dirty)tab.other='changed'
            else loaded(tab,disk)
          }
        }catch(e){tab.error=errorMessage(e)}
      }
      checkAfterSave.delete(tab)
      tab.writing=false
    }
    // The editor is still writable while the watcher readback is pending.
    return !tab.dirty
  }
  async function saveAll(){
    for(const tab of dirty.value)if(!await save(tab))return false
    return !dirty.value.length && !saving.value
  }
  async function resolveConflict(action:'disk'|'overwrite'|'cancel'){
    const current=conflict.value
    if(!current)return
    const {disk,tab}=current
    if(action==='disk'&&disk){
      try{
        const latest=await call<Disk>(library.value!.session,'read_article',{path:tab.path})
        if(current!==conflict.value)return
        if(latest.version!==disk.version){
          conflict.value={...current,disk:latest}
          tab.error='磁盘内容再次变化，请重新核对。'
          return
        }
        loaded(tab,latest)
      }catch(e){tab.error=errorMessage(e);return}
    }
    conflict.value=undefined
    if(action==='overwrite')void save(tab,disk?.version,!disk)
    void focus(tab)
  }
  return {tabs,active,dirty,saving,opening,conflict,open,focus,remove,clear,measure,
    compare,reconcile,save,saveAll,resolveConflict}
}
