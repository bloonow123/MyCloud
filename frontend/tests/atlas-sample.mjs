// Only the article paths, point names and edges participate in layout tests.
const groups = [
  ['数学/线性代数', ['向量','线性张成','基底','矩阵的秩','可逆矩阵','正交','正交投影','最小二乘','特征值']],
  ['数学/图论', ['顶点与边','顶点的度','路径','连通分量','广度优先搜索','深度优先搜索','有向无环图','树','邻接表']],
  ['语言/英语写作', ['claim 的语境','evidence 的用法','assumption','therefore','whereas','for instance','approximately','derive','scope']],
  ['艺术/摄影', ['快门时间','光圈','白平衡','对焦','取景','留白','直方图','逆光','透视']],
  ['计算机/数值计算', ['有效精度','向偶数舍入','相邻间距']],
  ['计算机/网络学习', ['域名解析','TCP','HTTPS']],
  ['计算机/数据结构', ['栈','队列','树的遍历']],
]

export function atlasSample(count=5000) {
  const points=Array.from({length:count},(_,i)=>{
    const batch=Math.floor(i/12)
    const [folder,names]=groups[batch%groups.length]
    const name=names[(Math.floor(batch/groups.length)+Math.floor(i%12/2))%names.length]
    const line=i*5+1
    return {path:folder+'/'+name+'.md',name:name+' · '+(i+1),line,endLine:line+4,references:[],version:'v1'}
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
