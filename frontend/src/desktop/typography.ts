export const typographyKey='mycloud:desktop:typography'

export const controls={
  textSize: {label:'渲染字号', min:12, max:32, step:1, unit:'px'},
  textHeight: {label:'渲染行高', min:1.2, max:2.6, step:0.05, unit:'倍'},
  paragraphGap: {label:'段间距', min:0, max:48, step:1, unit:'px'},
  pageWidth: {label:'正文宽度', min:420, max:1800, step:1, unit:'px'},
  sourceSize: {label:'源码字号', min:11, max:30, step:1, unit:'px'},
  sourceHeight: {label:'源码行高', min:1.2, max:2.6, step:0.05, unit:'倍'},
} as const
export type Metric=keyof typeof controls
export type Typography=Record<Metric,number> & {textFont:string; sourceFont:string}

const preferredFont='霞鹜文楷等宽'
export const defaults:Typography={
  textFont:preferredFont, textSize:24, textHeight:1.4, paragraphGap:10, pageWidth:1200,
  sourceFont:preferredFont, sourceSize:14, sourceHeight:1.4,
}

// A device preference is not part of a library. A damaged field must not
// prevent opening a document or discard the other usable preferences.
export function loadTypography():Typography {
  const result={...defaults}
  let saved:unknown
  try {
    saved=JSON.parse(localStorage.getItem(typographyKey) ?? 'null')
  } catch { return result }
  if (!saved || typeof saved!=='object') return result
  const values=saved as Record<string,unknown>
  // Older versions shared the source font and size with rendered code blocks.
  values.sourceFont ??= values.codeFont
  values.sourceSize ??= values.codeSize
  for (const key of ['textFont','sourceFont'] as const) {
    const value=values[key]
    if (typeof value==='string' && value.length<=128 && !/[\x00-\x1f\x7f]/.test(value)) result[key]=value
  }
  for (const key of Object.keys(controls) as Metric[]) {
    const value=values[key]
    const {min,max,step}=controls[key]
    if (typeof value!=='number' || !(value>=min && value<=max)) continue
    const ticks=(value-min)/step
    if (Math.abs(Math.round(ticks)-ticks)<1e-6) result[key]=value
  }
  return result
}

// Quote one literal family, then fall back for missing fonts and glyphs.
function fontStack(name:string,fallback:string) {
  if (name===preferredFont) return '"'+preferredFont+'", "LXGW WenKai Mono", '+fallback
  return name ? JSON.stringify(name)+', '+fallback : fallback
}

export function typographyStyle(p:Typography) {
  return {
    '--text-font':fontStack(p.textFont,'"Segoe UI","Microsoft YaHei","PingFang SC",sans-serif'),
    '--text-size':p.textSize+'px',
    '--text-height':p.textHeight,
    '--page-width':p.pageWidth+'px',
    '--source-font':fontStack(p.sourceFont,'var(--mono)'),
    '--source-size':p.sourceSize+'px',
    '--source-height':p.sourceHeight,
  }
}
