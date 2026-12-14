import { shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'

// A response from a previously selected library must not populate the new window.
export const desktopLibrary=shallowRef('')
export async function desktopCall<T>(library:string,op:string,args:object={}):Promise<T> {
  if (!library || desktopLibrary.value!==library) throw new Error('知识库已切换')
  const result=await invoke<T & {library:string}>('knowledge',{library,op,args})
    .catch(error=>{throw new Error(String(error))})
  if (desktopLibrary.value!==library || result?.library!==library) throw new Error('知识库已切换')
  return result
}
