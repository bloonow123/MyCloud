export type TextPoint = { id: string, title: string, text: string }
export type TopicData = {
  topics: { id: string, title: string, points: TextPoint[] }[]
  edges: [string, string][]
}
export type Position = { x: number, y: number }
export type Point = TextPoint & Position & { domain: Domain, hub: boolean, links: Link[] }
export type Domain = Position & { id: string, title: string, color: string, points: Point[], links: Link[] }
export type Link = { from: Point, to: Point, count: number }
export type Bridge = { a: Domain, b: Domain, links: Link[], count: number }
export type Layout = ReturnType<typeof layout>

// The six sample domains have fixed addresses. The scale tier, not the number
// of hits or the final few points, controls spacing inside a domain.
const addresses = [
  [-360, -128, '#386bdb'], [-20, -146, '#188c95'], [334, -128, '#8e5bc5'],
  [360, 187, '#b66735'], [16, 169, '#246fa7'], [-329, 187, '#428262'],
] as const

export function layout(data: TopicData, dense: boolean) {
  const step = dense ? 12 : 35
  const points = new Map<string,Point>()
  const domains = data.topics.map((topic, index) => {
    const [x,y,color] = addresses[index]
    const domain: Domain = { x,y,color,id:topic.id,title:topic.title,points:[],links:[] }
    domain.points = topic.points.map((source, ordinal) => {
      // Each nine-point sample has a hub and eight neighbours. Scatter hubs
      // along a golden-angle spiral; adding a group doesn't move older ones.
      const group = Math.floor(ordinal / 9), local = ordinal % 9
      const angle = group * 2.399963 + index
      const r = step * Math.sqrt(group + .2)
      const direction = angle + local * Math.PI / 4
      const length = local ? step * (.45 + (ordinal % 3)*.06) : 0
      const p: Point = {
        ...source, domain, hub:local===0, links:[],
        x:x + Math.cos(angle)*r + Math.cos(direction)*length,
        y:y + Math.sin(angle)*r + Math.sin(direction)*length,
      }
      points.set(p.id, p)
      return p
    })
    return domain
  })

  const links = new Map<string,Link>()
  const bridges = new Map<string,Bridge>()
  for (const [start, end] of data.edges) {
    const from = points.get(start)!, to = points.get(end)!
    const id = start + '>' + end
    let link = links.get(id)
    const first = !link
    if (!link) {
      link = {from,to,count:0}
      links.set(id,link)
      from.links.push(link)
      to.links.push(link)
    }
    link.count++
    const a = from.domain, b = to.domain
    if (a === b) {
      if (first) a.links.push(link)
    } else {
      const pair = [a.id,b.id].sort().join(':')
      let bridge = bridges.get(pair)
      if (!bridge) {
        bridge = {a,b,links:[],count:0}
        bridges.set(pair,bridge)
      }
      bridge.count++
      if (first) bridge.links.push(link)
    }
  }
  return { domains, points, bridges:[...bridges.values()], total:data.edges.length, dense }
}
