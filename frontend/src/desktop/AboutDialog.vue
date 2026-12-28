<script setup lang="ts">
import {computed,ref} from 'vue'
import {ArrowUpRight} from '@lucide/vue'
import {invoke} from '@tauri-apps/api/core'
import {version} from '../../package.json'
import license from '../../../LICENSE?raw'
import notices from '../../../THIRD_PARTY_NOTICES.md?raw'
import Modal from './Modal.vue'
import {errorMessage} from './api'

const emit=defineEmits<{close:[]}>()
const homepage='https://github.com/bloonow123/MyCloud'
const thirdParty=ref(false),query=ref(''),error=ref('')

// Keep the original text selectable. Never render license content as HTML or links.
const [intro,...sections]=notices.split(/^## /m)
const entries=sections.map(section=>{
  const [title,...lines]=section.split('\n')
  const text=lines.filter(line=>!line.startsWith('~~~')&&!line.startsWith('<!-- 自动生成区')).join('\n').trim()
  return {title,text}
})
const matches=computed(()=>{
  const term=query.value.trim().toLowerCase()
  return term?entries.filter(e=>e.title.toLowerCase().includes(term)||e.text.toLowerCase().includes(term)):entries
})
async function openHomepage(){
  error.value=''
  try{await invoke('open_web',{url:homepage})}
  catch(e){error.value=errorMessage(e)}
}
</script>

<template>
  <Modal title="关于 MyCloud" wide @close="emit('close')">
    <div class="identity">
      <img src="./cloud.svg" alt="">
      <div>
        <strong>MyCloud <span>v{{version}}</span></strong>
        <div class="credit">© 2026 Bloonow · OpenAI Codex 协助设计、开发与测试</div>
      </div>
      <button class="home" :title="homepage" @click="openHomepage">项目主页<ArrowUpRight/></button>
    </div>
    <p v-if="error" role="alert">{{error}}：{{homepage}}</p>
    <div class="choices" role="group" aria-label="许可内容">
      <button :aria-pressed="!thirdParty" @click="thirdParty=false">MIT 许可证</button>
      <button :aria-pressed="thirdParty" @click="thirdParty=true">第三方声明</button>
    </div>
    <pre v-if="!thirdParty" class="reader" tabindex="0" aria-label="MyCloud MIT 许可证">{{license}}</pre>
    <template v-else>
      <input v-model="query" aria-label="搜索第三方声明" placeholder="搜索组件、作者或许可文本，如 KaTeX">
      <div :key="query" class="reader" tabindex="0" role="region" aria-label="第三方声明">
        <p v-if="!query.trim()">{{intro.slice(intro.indexOf('\n')).trim()}}</p>
        <p v-if="!matches.length" role="status">未找到匹配的声明</p>
        <section v-for="entry in matches" :key="entry.title">
          <h3>{{entry.title}}</h3>
          <pre>{{entry.text}}</pre>
        </section>
      </div>
    </template>
  </Modal>
</template>

<style scoped>
.identity,.choices { display:flex; align-items:center; gap:10px; flex-wrap:wrap }
.identity img { width:40px }
strong { font-size:18px }
strong span,.credit { font-size:13px; color:var(--muted); font-weight:400 }
.home { color:var(--accent); margin-left:auto; gap:4px }
.choices { border-bottom:1px solid var(--line); margin:17px 0 12px; gap:4px }
.choices button { border-radius:5px 5px 0 0; font-size:14px }
.choices button[aria-pressed=true] { box-shadow:inset 0 -2px var(--accent); color:var(--accent); font-weight:600 }
.reader { margin:12px 0 0; padding:16px; background:var(--sidebar); border-radius:8px;
  height:clamp(155px, 88vh - 300px, 400px); max-height:none; overflow:auto; user-select:text; overflow-wrap:anywhere }
.reader:focus-visible { outline:2px solid var(--accent) }
.reader p { font-size:13px; margin:0 }
h3 { font-size:15px; line-height:1.5; font-weight:600; letter-spacing:normal; margin:0 0 8px; color:var(--accent) }
.reader > * + section { border-top:1px solid #cedfd7; margin-top:18px; padding-top:18px }
section pre { font:13px/1.7 var(--mono); max-height:none; padding:0; margin:0; overflow:visible }
</style>
