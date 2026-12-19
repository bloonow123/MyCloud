import type { Area, Layout, Position } from './mapLayout'

const washes=['#78989b','#c49251','#799767','#568f97','#28937e','#b4874f']
const tau=2*Math.PI
type Shore = {area:Area; rim:Position[]; inner:Position[]; phase:number}

// Work in local coordinates, centred on the allocated space (not on the
// label, which follows the dot for a one-point group).
function shore(area:Area, children:Shore[], parent?:Area, directDots?:Position[]):Shore {
  const a=(area.right-area.left)/2,b=(area.bottom-area.top)/2
  const rx=parent ? Math.min(a*.93,(parent.right-parent.left)*.325) : a
  const ry=parent ? Math.min(b*.93,(parent.bottom-parent.top)*.325) : b
  const phase=Array.from(area.id).reduce((h,c)=>(h*31+c.charCodeAt(0))%997,0)
  const n=area.members.length<4 ? 80 : 192
  const step=tau/n
  const reach=new Float64Array(n)
  // For each bearing, keep the farthest child coast. A small angular spread
  // and a soft shoulder join the lobes without moving or clipping a child.
  for (const child of children) {
    const g=child.area
    const dx=(g.left+g.right-area.left-area.right)/2
    const dy=(g.top+g.bottom-area.top-area.bottom)/2
    for (const p of child.rim) {
      const x=(p.x+dx)/rx,y=(p.y+dy)/ry
      const i=Math.round(Math.atan2(y,x)/step)
      const distance=Math.hypot(x,y)+.075
      for (let j=-12;j<=12;j++) {
        const k=(i+j+n)%n
        reach[k]=Math.max(reach[k],distance-.0018*j*j)
      }
    }
  }
  if (directDots?.length) {
    const cx=(area.left+area.right)/2, cy=(area.top+area.bottom)/2
    const pad=46
    for (const dot of directDots) {
      const dx=dot.x-cx, dy=dot.y-cy
      for (let m=0;m<8;m++) {
        const ang=m*tau/8
        const x=(dx+Math.cos(ang)*pad)/rx, y=(dy+Math.sin(ang)*pad)/ry
        const i=Math.round(Math.atan2(y,x)/step)
        const distance=Math.hypot(x,y)+.05
        for (let j=-10;j<=10;j++) {
          const k=(i+j+n)%n
          reach[k]=Math.max(reach[k],distance-.002*j*j)
        }
      }
    }
  }
  const rim:Position[]=[],inner:Position[]=[]
  for (let i=0;i<n;i++) {
    const t=i*step, x=Math.cos(t), y=Math.sin(t)
    const coast=.87+.084*Math.sin(3*t+phase)+.063*Math.sin(5*t-phase)+.037*Math.cos(8*t+phase)
    const relief=.016*Math.sin(13*t+phase)+.009*Math.cos(27*t-phase)+.006*Math.sin(55*t+phase+2*Math.cos(7*t))
    let lobe=0
    for (let j=-4;j<=4;j++) lobe+=reach[(i+j+n)%n]*(5-Math.abs(j))/25
    const r=Math.min(.99/Math.max(Math.abs(x),Math.abs(y)),Math.max(coast,lobe)+relief)
    const gap=.12+.04*Math.sin(4*t-phase)+.023*Math.cos(7*t+phase)+.013*Math.sin(17*t)
    rim.push({x:x*rx*r,y:y*ry*r})
    inner.push({x:x*rx*(r-gap),y:y*ry*(r-gap)})
  }
  return {area,rim,inner,phase}
}

export function shorelines(layout:Layout) {
  const families=new Map(layout.regions.map(area=>[area.id,{area,children:[] as Shore[]}]))
  const groups=layout.groups.map(area=>{
    const family=families.get(area.region)!
    const child=shore(area,[],family.area)
    family.children.push(child)
    return child
  })
  const directByRegion=new Map<string,Position[]>()
  for (const dot of layout.dots.values()) {
    if (dot.group!==null) continue
    let list=directByRegion.get(dot.region)
    if (!list) directByRegion.set(dot.region,list=[])
    list.push(dot)
  }
  const regions=Array.from(families.values(),({area,children})=>shore(area,children,undefined,directByRegion.get(area.id)))
  return {regions,groups}
}

function contour(ring:Position[]) {
  const path=new Path2D()
  const last=ring[ring.length-1]
  path.moveTo((last.x+ring[0].x)/2,(last.y+ring[0].y)/2)
  for (let i=0;i<ring.length;i++) {
    const p=ring[i],next=ring[(i+1)%ring.length]
    path.quadraticCurveTo(p.x,p.y,(p.x+next.x)/2,(p.y+next.y)/2)
  }
  path.closePath()
  return path
}

// Fill a ribbon rather than tracing a constant-width stroke. The pressure
// drops to almost zero between the longer marks. Cache the geometry once.
function brush(ring:Position[], phase:number, size:number) {
  const outline=contour(ring)
  const ink=new Path2D(outline)
  ink.addPath(contour(ring.map((p,i)=>{
    const t=tau*i/ring.length
    const pressure=.5+.34*Math.sin(3*t+phase)+.16*Math.cos(7*t+phase)
    const d=size*(.001+.010*pressure*pressure)/Math.hypot(p.x,p.y)
    return {x:p.x*(1-d),y:p.y*(1-d)}
  })))
  return {outline,ink}
}

export function clouds(shores:Shore[], colors:Map<string,string>) {
  return shores.map(({area,rim,inner,phase})=>{
    if (!colors.has(area.region)) {
      colors.set(area.region,area.region==='@unassigned'?'#819394':washes[colors.size%washes.length])
    }
    const size=Math.min(area.right-area.left,area.bottom-area.top)
    const outer=brush(rim,phase,size)
    const bank=brush(inner,phase+2.7,size*.83)
    return {area,color:colors.get(area.region)!,...outer,bank}
  })
}
export type Cloud = ReturnType<typeof clouds>[number]

export function paintCloud(ctx:CanvasRenderingContext2D,cloud:Cloud,center:Position,zoom:number,
                           opacity:number,accent:boolean) {
  const {area,color,outline,bank}=cloud
  const sub=area.id!==area.region
  const empty=!area.members.length
  const w=area.right-area.left,h=area.bottom-area.top
  ctx.save()
  ctx.translate(center.x,center.y)
  ctx.scale(zoom,zoom)
  const shoreColor=sub?'#718b76':'#b28a50'
  ctx.lineJoin='round'
  ctx.strokeStyle=shoreColor
  if (empty) {
    ctx.globalAlpha=opacity*(accent ? .22 : .12)
    ctx.fillStyle=color+'38'
    ctx.fill(outline)
    ctx.globalAlpha=opacity*(accent ? .65 : .42)
    ctx.strokeStyle=shoreColor
    ctx.lineWidth=(accent ? 1.5 : 1.15)/zoom
    ctx.setLineDash([7/zoom,5/zoom])
    ctx.stroke(outline)
    ctx.setLineDash([])
    ctx.globalAlpha=opacity*(accent ? .26 : .14)
    ctx.strokeStyle=color
    ctx.lineWidth=.85/zoom
    ctx.stroke(bank.outline)
    ctx.restore()
    return
  }
  const shortSide=Math.min(w,h)*zoom
  const haze=Math.min(16,shortSide*.075)
  for (let size=1;size<=6;size++) {
    ctx.globalAlpha=.023*opacity
    ctx.lineWidth=size*haze*.36/zoom
    ctx.stroke(outline)
  }
  ctx.globalAlpha=opacity
  ctx.fillStyle=shoreColor+(sub?'16':'1a')
  ctx.fill(outline)
  const wash=ctx.createLinearGradient(-w*.09,-h*.47,w*.08,h*.46)
  wash.addColorStop(0,color+'22')
  wash.addColorStop(.35,color+'55')
  wash.addColorStop(.53,color+'45')
  wash.addColorStop(.55,color+'36')
  wash.addColorStop(.57,color+'43')
  wash.addColorStop(.84,color+'39')
  wash.addColorStop(1,color+'16')
  ctx.fillStyle=wash;ctx.fill(bank.outline)
  function stroke({outline,ink}:typeof bank, pigment:string) {
    ctx.strokeStyle=ctx.fillStyle=pigment
    ctx.globalAlpha=opacity*(accent ? .52 : .32)*Math.min(1,360/shortSide)
    ctx.fill(ink,'evenodd')
    ctx.globalAlpha=opacity*(accent ? .42 : .19)
    ctx.lineWidth=.86/zoom
    ctx.stroke(outline)
    ctx.globalAlpha=opacity*.065
    ctx.lineWidth=3.2/zoom
    ctx.stroke(outline)
  }
  stroke(cloud,shoreColor)
  stroke(bank,color)
  ctx.restore()
}
