import type { Area, Position } from './mapLayout'

// An island represents a whole area, not the density or value of its points.
// The same local outline serves as the clickable target at overview scales.
const washes=['#7b9d99','#d3974f','#7f9e64','#549998','#209379','#b3854b']
export type Cloud = {area:Area; outline:Path2D; color:string}

export function clouds(areas:Area[], colors:Map<string,string>):Cloud[] {
  return areas.map(area=>{
    if (!colors.has(area.region)) {
      colors.set(area.region,area.region==='@unassigned'?'#819394':washes[colors.size%washes.length])
    }
    // Stable low-frequency lobes, with a little asymmetry in the shoreline.
    // Fit x and y separately so a long, narrow domain needn't look like a box.
    const phase=Array.from(area.id).reduce((h,c)=>(h*31+c.charCodeAt(0))%997,0)
    const ring=Array.from({length:48},(_,i)=>{
      const t=2*Math.PI*i/48
      const r=.83+.12*Math.sin(t*3+phase)+.083*Math.sin(t*5-phase)+.05*Math.sin(t*8+phase)
      return {x:Math.cos(t)*r,y:Math.sin(t)*r}
    })
    const xs=ring.map(p=>p.x),ys=ring.map(p=>p.y)
    const left=Math.min(...xs),top=Math.min(...ys)
    const w=Math.max(...xs)-left,h=Math.max(...ys)-top
    for (const p of ring) {
      p.x=((p.x-left)/w-.5)*(area.right-area.left)*.94
      p.y=((p.y-top)/h-.5)*(area.bottom-area.top)*.94
    }
    const outline=new Path2D()
    const last=ring[ring.length-1]
    outline.moveTo((last.x+ring[0].x)/2,(last.y+ring[0].y)/2)
    for (let i=0;i<ring.length;i++) {
      const p=ring[i],next=ring[(i+1)%ring.length]
      outline.quadraticCurveTo(p.x,p.y,(p.x+next.x)/2,(p.y+next.y)/2)
    }
    outline.closePath()
    return {area,color:colors.get(area.region)!,outline}
  })
}

export function paintCloud(ctx:CanvasRenderingContext2D,cloud:Cloud,center:Position,zoom:number,
                           opacity:number,accent:boolean) {
  const {area,color,outline}=cloud
  const w=area.right-area.left,h=area.bottom-area.top
  ctx.save()
  ctx.translate(center.x,center.y)
  ctx.scale(zoom,zoom)
  const wash=ctx.createLinearGradient(-w*.14,-h*.42,w*.21,h*.43)
  wash.addColorStop(0,color+'28')
  wash.addColorStop(.38,color+'5f')
  wash.addColorStop(.7,color+'42')
  wash.addColorStop(1,color+'18')
  ctx.lineJoin='round'
  ctx.strokeStyle=color
  // Soft edge at a bounded cost, without a full-size blur per area and frame.
  const haze=Math.min(13,Math.min(w,h)*zoom*.065)
  for (let size=1;size<=5;size++) {
    ctx.globalAlpha=.026*opacity
    ctx.lineWidth=size*haze*.42/zoom
    ctx.stroke(outline)
  }
  ctx.globalAlpha=opacity
  ctx.fillStyle=wash;ctx.fill(outline)
  ctx.lineWidth=(accent?1.6:1)/zoom
  ctx.globalAlpha=opacity*(accent ? .94 : .53)
  ctx.stroke(outline)
  ctx.scale(.91,.90)
  ctx.globalAlpha=.26*opacity
  ctx.stroke(outline)
  ctx.restore()
}
