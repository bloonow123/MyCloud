import type { Layout } from './mapLayout'
import type { Link } from './points'

export type Layer = 'region'|'group'|'point'
export type Citation = {from:string; link:Link}
export type Connection = {
  from:string; to:string; fromName:string; toName:string; items:Citation[]
}

// Group on the full addresses, not titles. Keep the source of each occurrence
// so zooming out and back never turns an aggregate into a synthetic citation.
export function connections(layout:Layout, layer:Layer) {
  const areas = layer==='region' ? layout.regions : layer==='group' ? layout.groups : []
  const labels = new Map(areas.map(a=>[a.id,a.name]))
  const pairs = new Map<string,Connection>()
  for (const dot of layout.dots.values()) {
    const source = dot.point.id
    for (const link of dot.point.references) {
      const target = layout.dots.get(link.target)
      if (!target || source===link.target) continue
      const from = layer==='region' ? (dot.region ?? source) : layer==='group' ? (dot.group ?? source) : source
      const to = layer==='region' ? (target.region ?? link.target) : layer==='group' ? (target.group ?? link.target) : link.target
      const key = JSON.stringify([from,to])
      let edge = pairs.get(key)
      if (!edge) {
        edge = {from,to,fromName:labels.get(from) ?? dot.point.name,toName:labels.get(to) ?? target.point.name,items:[]}
        pairs.set(key,edge)
      }
      edge.items.push({from:source,link})
    }
  }
  return [...pairs.values()]
}
