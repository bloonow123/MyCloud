import type { Bridge, Domain, Layout, Point, Position } from './mapLayout'

export type Hit = Point | Domain | Bridge
type Box = { x:number, y:number, w:number, h:number, target:Hit }
export type Camera = { scale:number, x:number, y:number }

export function paint(canvas:HTMLCanvasElement, graph:Layout, camera:Camera, hits:Set<string>|null,
                      selected?:Point, hover?:Hit) {
  const ctx = canvas.getContext('2d')!
  const width = canvas.clientWidth, height = canvas.clientHeight
  const dpr = Math.min(window.devicePixelRatio, 2)
  if (!width || !height) return []
  if (canvas.width !== Math.round(width*dpr) || canvas.height !== Math.round(height*dpr)) {
    canvas.width = Math.round(width*dpr)
    canvas.height = Math.round(height*dpr)
  }
  const {scale,x,y} = camera
  const k = scale * Math.min(width/1060, height/710)
  const ox = width/2 + x, oy = height/2 + y
  const px = (p:Position) => p.x*k+ox, py = (p:Position) => p.y*k+oy
  const visible = (p:Position,r:number) => px(p)>-r && px(p)<width+r && py(p)>-r && py(p)<height+r
  const radius = Math.min(5,Math.max(graph.dense ? 1 : 1.8, k * (graph.dense ? 1.32 : 3.2)))
  const detailed = scale >= (graph.dense ? 3.5 : 1.75)
  const boxes:Box[] = [], labels:Box[] = []
  const domains = graph.domains.filter(d=>visible(d,155*k+42))
  ctx.setTransform(dpr,0,0,dpr,0,0)
  ctx.clearRect(0,0,width,height)

  function label(target:Hit, text:string, color:string, size:number, cx:number, cy:number, force=false) {
    ctx.font = '600 '+size+'px "Segoe UI", "Microsoft YaHei UI", sans-serif'
    const w = ctx.measureText(text).width + 18, h=size+12
    const left = Math.max(5,Math.min(width-w-5,cx-w/2))
    const top = Math.max(5,Math.min(height-h-5,cy-h/2))
    if (!force && labels.some(b=>left<b.x+b.w+4 && left+w>b.x-4 && top<b.y+b.h+4 && top+h>b.y-4)) return
    labels.push({x:left,y:top,w,h,target})
    ctx.beginPath()
    ctx.roundRect(left,top,w,h,6)
    ctx.fillStyle='#ffffffef'
    ctx.fill()
    ctx.lineWidth=1
    ctx.strokeStyle=color+(force?'aa':'32')
    ctx.stroke()
    ctx.fillStyle=color
    ctx.textBaseline='middle'
    ctx.fillText(text,left+9,top+h/2)
  }

  function line(a:Position,b:Position) {
    ctx.moveTo(px(a),py(a))
    ctx.lineTo(px(b),py(b))
  }

  for (const d of domains) {
    const glow = ctx.createRadialGradient(px(d),py(d),0,px(d),py(d),150*k)
    glow.addColorStop(0,d.color+'15')
    glow.addColorStop(.75,d.color+'0d')
    glow.addColorStop(1,d.color+'00')
    ctx.fillStyle=glow
    ctx.fillRect(px(d)-150*k,py(d)-150*k,300*k,300*k)
    ctx.beginPath()
    for (const {from,to} of d.links) {
      if (visible(from,8) || visible(to,8)) line(from,to)
    }
    ctx.strokeStyle=d.color+(hits?'1a':graph.dense&&!detailed?'36':'58')
    ctx.lineWidth=detailed?1.1:.85
    ctx.stroke()
  }

  // The labels are also hit targets for opening the list of individual references.
  for (const bridge of graph.bridges) {
    const {a,b} = bridge
    ctx.beginPath()
    if (detailed) {
      for (const {from,to} of bridge.links) line(from,to)
    } else {
      line(a,b)
    }
    ctx.strokeStyle=hover===bridge?'#336be0':hits?'#bac8df55':detailed?'#94aaca65':'#b7c7e4'
    ctx.lineWidth=detailed?1:2
    ctx.stroke()
    const mx=(px(a)+px(b))/2, my=(py(a)+py(b))/2
    if (!detailed && mx>0 && mx<width && my>0 && my<height) {
      label(bridge,bridge.count+'','#657da8',12,mx,my,hover===bridge)
    }
  }

  const focus = hover && 'hub' in hover ? hover : selected
  if (focus) {
    ctx.beginPath()
    for (const link of focus.links) line(link.from,link.to)
    ctx.strokeStyle='#3564cc'
    ctx.lineWidth=1.8
    ctx.stroke()
  }

  // Batch points by paint. Text and hit boxes only cover the visible viewport.
  const important:Point[] = []
  for (const domain of domains) {
    for (const hub of [false,true]) {
      ctx.beginPath()
      const r=radius*(hub?1.55:1)
      for (const p of domain.points) {
        if (p.hub!==hub || !visible(p,r)) continue
        const x=px(p), y=py(p)
        const hot=hits?.has(p.id)
        if (hot || focus===p || selected===p) important.push(p)
        else {
          ctx.moveTo(x+r,y)
          ctx.arc(x,y,r,0,2*Math.PI)
        }
        const side=Math.max(r,4)
        boxes.push({x:x-side,y:y-side,w:side*2,h:side*2,target:p})
      }
      ctx.fillStyle=domain.color+(hits?'30':hub?'ff':'cb')
      ctx.fill()
    }
    if (!detailed && visible(domain,130*k)) {
      label(domain,domain.title+'  '+domain.points.length,domain.color,14,px(domain),py(domain)-137*k)
    }
  }
  for (const p of important) {
    const active=focus===p || selected===p
    const r = active?7:Math.max(2.2,radius*1.4)
    ctx.beginPath()
    ctx.arc(px(p),py(p),r,0,2*Math.PI)
    ctx.fillStyle=active?'#1d4fc4':'#ee8a13'
    ctx.fill()
    ctx.lineWidth=active?2:1
    ctx.strokeStyle='#fff'
    ctx.stroke()
  }
  for (const p of important.slice(0,22)) {
    if (p!==focus) label(p,p.title,'#945421',12,px(p),py(p)-19)
  }
  if (detailed && !hits) {
    const all = scale >= (graph.dense?10:4)
    for (const {target} of boxes) {
      const p=target as Point
      if (p===focus || (!p.hub && !all) || labels.length>48) continue
      label(p,p.title,p.domain.color,12,px(p),py(p)-22)
    }
  }
  if (focus && visible(focus,8)) label(focus,focus.title,'#1d4fc4',13,px(focus),py(focus)-24,true)
  return [...boxes,...labels]
}
