import { shallowRef } from 'vue'
import topics from '../../../samples/demo-topics.json'
import type { KnowledgePoint, Link } from '../points'
import type { Page } from '../tree'

const groups = [
  ...topics,
  { id:'numbers', topics:'计算机 / 数值计算', sections:[
    ['precision','有效精度','浮点数能表示的有效数字有限，不能用显示的小数位数判断精度。'],
    ['rounding','向偶数舍入','两个候选值等距时，选择最低有效位为偶数的一侧。'],
    ['ulp','相邻间距','当二进制指数改变时，相邻浮点数的间距也可能改变。'],
  ] },
  { id:'network', topics:'计算机 / 网络学习', sections:[
    ['dns','域名解析','DNS 用于查询域名对应的资源记录。'],
    ['tcp','TCP','TCP 向应用提供可靠、有序的字节流。'],
    ['https','HTTPS','浏览器通过安全连接传输 HTTP 消息。'],
  ] },
  { id:'structures', topics:'计算机 / 数据结构', sections:[
    ['stack','栈','最后入栈的元素最先出栈。'],
    ['queue','队列','先入队的元素先出队。'],
    ['tree','树的遍历','先序遍历先访问当前节点，再依次遍历子树。'],
  ] },
]

// Match the size and link density of backend/tests/map_sample.py. Every path
// ends in a synthetic excerpt, never in an editable document from the library.
export function atlasSample() {
  const pages = new Map<string,Page>()
  const excerpts = new Map<string,string>()
  function add(id:string, title:string, parent:string|null) {
    if (!pages.has(id)) pages.set(id,{id,title,parent,revision:1,position:pages.size})
  }
  for (const group of groups) {
    const [region, branch] = group.topics.split('|')[0].split(' / ')
    add(region,region,null)
    add(group.id,branch,region)
    for (const [key,name,text] of group.sections) {
      const id=group.id+'/'+key
      add(id,name,group.id)
      excerpts.set(id,text)
    }
  }
  const tree = {
    notes:shallowRef([...pages.values()]),
    path(id:string|null) {
      const path:Page[]=[]
      for (let page=id && pages.get(id);page;page=page.parent && pages.get(page.parent)) path.unshift(page)
      return path
    },
  }
  const count=5000
  const points=Array.from({length:count},(_,i):KnowledgePoint=>{
    const batch=Math.floor(i/12)
    const group=groups[batch%groups.length]
    const section=(Math.floor(batch/groups.length)+Math.floor(i%12/2))%group.sections.length
    const [key,name]=group.sections[section]
    const note=group.id+'/'+key
    const lit=i%17!==0
    const evidence=lit ? {note,anchor:null} : null
    const next=String((i+1)%count)
    const references:Link[]=[{target:next,context:'相邻概念',evidence}]
    if (i%3===0) references.push({target:String((i+40)%count),context:'跨组对照',evidence})
    if (i%7===0) references.push({target:next,context:'另一处说明',evidence})
    return {
      id:String(i),name:name+' · '+(i+1),home:group.id,lit,question:lit?'':'如何理解「'+name+'」？',
      aliases:[],visits:null,references,
      bindings:evidence?[{...evidence,kind:'page',start:0,end:1,revision:1,state:'ok',title:'示例 · '+name}]:[],
    }
  })
  return {points,tree,excerpts}
}
