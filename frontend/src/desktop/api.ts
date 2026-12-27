import {invoke} from '@tauri-apps/api/core'

export type Entry = {path:string; dir:boolean; version:string|null}
export type Library = {
  session:string; name:string; generation:number; watching:boolean
  entries:Entry[]; errors:string[]
}
export type Disk = {text:string; version:string}
export type Saved = {status:'saved'; version:string}|{status:'conflict'; disk:Disk|null}
export type Place = {path:string; line?:number; version?:string; column?:number; length?:number}
export type Location = Required<Pick<Place,'path'|'line'|'version'>> & {excerpt:string}
export type Point = {version:string; path:string; name:string; line:number; endLine:number; references:Edge[]}
export type Edge = {path:string; name:string; line:number}
export type Todos = {version:string|null; items:string[]}
export type Occurrence = {
  path:string; version:string; line:number; alias:string; origin:string|null
  target:string; point:string|null; image:boolean; message:string; repairable:boolean
}
export type Operation =
  | {action:'create'; path:string; dir:boolean}
  | {action:'move'|'copy'; path:string; to:string}
  | {action:'recycle'; path:string; assets:boolean; dir:boolean; generation:number}
  | {action:'repair'; from:string; point:string|null; to:string; replacement:string|null; image:boolean; generation:number}
export type Outcome = {updated:string[]; warnings:string[]}
export function call<T>(session:string,cmd:string,args:Record<string,unknown>={}) {
  return invoke<T>(cmd,{...args,session})
}
export function title(path:string) {return path.slice(path.lastIndexOf('/')+1).replace(/\.md$/i,'')}
export function parent(path:string) {return path.slice(0,Math.max(0,path.lastIndexOf('/')))}
export function child(dir:string,name:string){return dir?dir+'/'+name:name}
export function errorMessage(error:unknown){return error instanceof Error?error.message:String(error)}
