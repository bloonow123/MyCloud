import topics from '../../samples/demo-topics.json' with {type:'json'}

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

// Synthetic Markdown projection; all references target real path/name pairs.
export function atlasSample(count=5000) {
  const points=Array.from({length:count},(_,i)=>{
    const batch=Math.floor(i/12)
    const group=groups[batch%groups.length]
    const [region,branch]=group.topics.split('|')[0].split(' / ')
    const section=(Math.floor(batch/groups.length)+Math.floor(i%12/2))%group.sections.length
    const [,name]=group.sections[section]
    const line=i*5+1
    return {path:region+'/'+branch+'/'+name+'.md',name:name+' · '+(i+1),line,endLine:line+4,references:[],version:'v1'}
  })
  points.forEach((source,i)=>{
    function cite(index,line){
      const {path,name}=points[index%count]
      source.references.push({path,name,line:source.line+line})
    }
    cite(i+1,1)
    if (i%3===0) cite(i+40,2)
    if (i%7===0) cite(i+1,3)
  })
  return points
}
