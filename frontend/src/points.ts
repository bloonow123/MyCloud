import type { Point } from './desktop/api'

export type Link = {target:string; line:number}
type Node = {id:string; name:string; references:Link[]}
export type ArticlePoint = Node & Pick<Point,'path'|'version'|'line'|'endLine'>
export type KnowledgePoint = ArticlePoint | (Node & {todo:number})

// Keys are private to the canvas. The address in an article is still the
// relative path plus its local name; neither can contain a NUL separator.
function key(path:string,name:string) { return path+'\0'+name }

export function isLit(point:KnowledgePoint):point is ArticlePoint { return 'path' in point }

export function mapPoints(points:readonly Point[],todos:readonly string[]):KnowledgePoint[] {
  const result:KnowledgePoint[]=points.map(({path,name,line,endLine,references,version})=>({
    id:key(path,name), path, name, line, endLine, version,
    references:references.map(edge=>({target:key(edge.path,edge.name),line:edge.line})),
  }))
  // Hand-edited lists can contain duplicates. Address the exact occurrence;
  // never treat two TODOs, or a TODO and an article point, as one identity.
  const seen=new Map<string,number>()
  todos.forEach((name,todo)=>{
    const index=seen.get(name) ?? 0
    seen.set(name,index+1)
    result.push({id:'\0'+index+'\0'+name,name,todo,references:[]})
  })
  return result
}
