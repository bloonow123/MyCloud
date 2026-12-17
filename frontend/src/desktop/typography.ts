export const typographyKey='mycloud:desktop:typography'

export const controls={
  textSize: {label:'正文字号', min:12, max:32, step:1, unit:'px'},
  textHeight: {label:'正文行高', min:1.2, max:2.6, step:0.05, unit:'倍'},
  paragraphGap: {label:'段间距', min:0, max:48, step:1, unit:'px'},
  pageWidth: {label:'正文最大宽度', min:420, max:1800, step:1, unit:'px'},
  codeSize: {label:'代码字号', min:11, max:30, step:1, unit:'px'},
  sourceHeight: {label:'源码行高', min:1.2, max:2.6, step:0.05, unit:'倍'},
  blockHeight: {label:'代码块行高', min:1.2, max:2.6, step:0.05, unit:'倍'},
} as const
export type Metric=keyof typeof controls
export type Typography=Record<Metric,number> & {textFont:string; codeFont:string}

export const defaults:Typography={
  textFont:'', textSize:17, textHeight:1.9, paragraphGap:12, pageWidth:790,
  codeFont:'', codeSize:15, sourceHeight:1.8, blockHeight:1.65,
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
  for (const key of ['textFont','codeFont'] as const) {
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
  return name ? JSON.stringify(name)+', '+fallback : fallback
}

export function typographyStyle(p:Typography) {
  return {
    '--text-font':fontStack(p.textFont,'"Segoe UI","Microsoft YaHei","PingFang SC",sans-serif'),
    '--text-size':p.textSize+'px',
    '--text-height':p.textHeight,
    '--page-width':p.pageWidth+'px',
    '--code-font':fontStack(p.codeFont,'var(--mono)'),
    '--code-size':p.codeSize+'px',
    '--source-height':p.sourceHeight,
    '--block-height':p.blockHeight,
  }
}
