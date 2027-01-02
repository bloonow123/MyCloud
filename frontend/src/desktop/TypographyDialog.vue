<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { CodeXml, Info, Monitor, RotateCcw, Type, X } from '@lucide/vue'
import { modeLabels } from '../editor'
import { controls, defaults, typographyKey, typographyStyle, type Metric, type Typography } from './typography'

const settings=defineModel<Typography>({required:true})
const props=defineProps<{source:boolean; paper?:HTMLElement}>()
const emit=defineEmits<{close:[];about:[]}>()
const original=settings.value
const modal=ref<HTMLDialogElement>()
const sourceTab=ref(props.source)
const fonts=shallowRef<string[]>()
const width=ref(0)
const measure=new ResizeObserver(([entry])=>{width.value=Math.round(entry.contentRect.width)})
const error=ref('')
const fontKey=computed(()=>sourceTab.value?'sourceFont':'textFont')
const fontLabel=computed(()=>sourceTab.value?'源码字体':'渲染字体')
const metrics=computed<Metric[]>(()=>sourceTab.value
  ? ['sourceSize','sourceHeight']
  : ['textSize','textHeight','paragraphGap','pageWidth'])

onMounted(async()=>{
  modal.value!.showModal()
  if (props.paper && !props.source) measure.observe(props.paper)
  try {
    fonts.value=await invoke<string[]>('list_fonts')
  } catch {
    fonts.value=[]
  }
})
onUnmounted(()=>measure.disconnect())

function adjust(key:Metric,event:Event) {
  const input=event.target as HTMLInputElement
  // A partially typed value (e.g. the first digit of 24) isn't a new layout.
  if (input.validity.valid) settings.value={...settings.value,[key]:input.valueAsNumber}
}

function cancel() {
  settings.value=original
  emit('close')
}

function apply() {
  try {
    localStorage.setItem(typographyKey,JSON.stringify(settings.value))
  } catch {
    error.value='无法保存本机排版设置。请重试，或取消以还原。'
    return
  }
  emit('close')
}
</script>

<template>
  <dialog ref="modal" class="typography-dialog" aria-label="排版设置" :style="typographyStyle(settings)" @cancel.prevent="cancel" @click.self="cancel">
    <form @submit.prevent="apply">
      <div class="heading">
        <h2>排版设置</h2>
        <button type="button" class="icon" aria-label="关闭排版设置" title="取消并关闭 (Esc)" @click="cancel"><X/></button>
      </div>
      <div class="sections" role="group" aria-label="排版类别">
        <button type="button" :aria-pressed="!sourceTab" @click="sourceTab=false"><Type/>{{ modeLabels.live }}</button>
        <button type="button" :aria-pressed="sourceTab" @click="sourceTab=true"><CodeXml/>{{ modeLabels.raw }}</button>
      </div>
      <div class="controls" :key="fontKey">
        <label class="family">
          {{ fontLabel }}
          <select :aria-label="fontLabel" :value="settings[fontKey]" :disabled="!fonts"
            @change="settings={...settings,[fontKey]:($event.target as HTMLSelectElement).value}">
            <option value="">{{ sourceTab?'默认等宽字体':'系统默认字体' }}</option>
            <option v-if="settings[fontKey] && !fonts?.includes(settings[fontKey])" :value="settings[fontKey]">
              {{ settings[fontKey] }}{{ fonts?.length?'（未安装）':'' }}
            </option>
            <option v-for="font in fonts" :key="font" :value="font">{{ font }}</option>
          </select>
        </label>
        <p v-if="fonts && !fonts.length" class="tip">暂时无法读取本机字体，仍可调整其他选项。</p>
        <div v-for="key in metrics" :key="key" class="metric">
          <label :for="key">{{ controls[key].label }}</label>
          <div class="number">
            <input :id="key" type="number" required :aria-label="controls[key].label" :min="controls[key].min"
              :max="controls[key].max" :step="controls[key].step" :value="settings[key]" @input="adjust(key,$event)">
            {{ controls[key].unit }}
          </div>
          <input type="range" :aria-label="controls[key].label+'滑块'" :min="controls[key].min" :max="controls[key].max"
            :step="controls[key].step" :value="settings[key]" @input="adjust(key,$event)"
            :style="{'--fill':(settings[key]-controls[key].min)/(controls[key].max-controls[key].min)*100+'%'}">
        </div>
        <p v-if="sourceTab" class="tip">仅影响源码显示。按 Ctrl+/ 切换编辑模式。</p>
        <p v-else class="tip">阅读沿用即时渲染。代码块和表格为渲染字号的 95%。
          <span v-if="width && width<settings.pageWidth">受窗口限制，当前预览宽度为 {{ width }} px。</span>
        </p>
        <div class="specimen" aria-label="字体预览">
          <code v-if="sourceTab">## 山间有云<br>案上有**书**。</code>
          <span v-else>山间有云，案上有书。<br>MyCloud 0123</span>
        </div>
      </div>
      <div class="bottom">
        <p v-if="error" role="alert">{{ error }}</p>
        <div v-else class="local"><Monitor/>仅保存在这台电脑上
          <button type="button" class="about" @click="emit('about')"><Info/>关于 MyCloud</button>
        </div>
        <div class="buttons">
          <button type="button" class="reset" title="恢复全部排版默认值" @click="settings={...defaults}"><RotateCcw/>恢复默认</button>
          <button type="button" class="cancel" @click="cancel">取消</button>
          <button class="primary" type="submit">应用</button>
        </div>
      </div>
    </form>
  </dialog>
</template>

<style scoped>
dialog {
  margin:auto; width:min(438px,94vw); height:min(710px,92dvh);
  border-radius:14px; background:var(--mc-paper); border:1px solid var(--line);
  box-shadow:0 16px 54px #163c3338;
}
dialog::backdrop { background:#17332c33 }
form { height:100%; display:flex; flex-direction:column; font-size:14px }
.heading,.buttons,.local,.number,.sections { display:flex; align-items:center }
.heading { justify-content:space-between; padding:14px 16px 10px 22px }
h2 { font-size:19px; font-weight:650 }
.sections { margin:0 20px; background:var(--sidebar); padding:4px; border-radius:9px }
.sections button { flex:1; color:var(--muted); height:32px; font-size:13px }
.sections button[aria-pressed=true] {
  background:var(--mc-paper); color:var(--accent); box-shadow:0 1px 5px #183e3714; font-weight:600;
}
.controls { flex:1; overflow:auto; padding:16px 22px 12px }
.family { display:block }
select,.number { border:1px solid #cadad3; background:#fff; border-radius:7px; color:var(--ink) }
select { display:block; width:100%; font:inherit; height:36px; margin-top:9px; padding:0 7px }
.metric {
  display:grid; grid-template-columns:1fr auto; align-items:center; gap:4px;
  margin-top:12px;
}
.number { padding-right:8px; color:var(--muted); font-size:12px; gap:2px }
.number input {
  background:none; width:62px; padding:0 4px; height:29px; border:none; text-align:right;
  color:var(--ink); font:14px var(--mono); outline:none;
}
.number:focus-within,select:focus-visible { outline:2px solid var(--accent); outline-offset:1px }
.number:has(input:invalid) { border-color:var(--mc-citation) }
input[type=range] {
  grid-column:1/-1; width:100%; height:20px; margin:0; cursor:pointer; appearance:none;
  background:linear-gradient(to right,var(--accent) var(--fill),var(--line) var(--fill)) center / 100% 4px no-repeat;
}
input[type=range]::-webkit-slider-thumb {
  appearance:none; width:15px; height:15px; border-radius:50%; background:var(--mc-paper);
  border:2px solid var(--accent); box-shadow:0 1px 3px #183e3726;
}
input[type=range]:focus-visible { outline:2px solid var(--accent); outline-offset:3px }
.tip,.local { color:var(--muted); font-size:12px; line-height:1.65 }
.tip { margin-top:10px }
.specimen {
  margin-top:12px; padding:10px 12px; border-radius:9px; overflow-wrap:anywhere;
  background:linear-gradient(100deg,#edf5f1 10%,#edf5f166),url('./mountains.svg') right bottom / cover;
}
.specimen span { display:block; font:var(--text-size)/var(--text-height) var(--text-font) }
.specimen code { display:block; font:var(--source-size)/var(--source-height) var(--source-font) }
.bottom { padding:10px 20px 12px; border-top:1px solid var(--line) }
.bottom [role=alert] { color:var(--mc-citation); font-size:13px }
.local { gap:6px }
.about { margin-left:auto; height:25px; padding:0 4px; font-size:12px; color:var(--accent) }
.buttons { margin-top:8px; gap:9px }
.bottom svg { width:15px; height:15px }
.reset { margin-right:auto; gap:6px; color:var(--muted); padding:0 4px }
.cancel { border:1px solid var(--line); padding-inline:14px }
@media (max-height:680px) {
  .heading { padding-block:9px }
  .controls { padding-block:13px }
  .metric { margin-top:9px; gap:2px }
  .bottom { padding-block:9px }
  .buttons { margin-top:6px }
}
</style>
