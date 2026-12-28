<script setup lang="ts">
import {ref} from 'vue'
import {ArrowLeft, FolderOpen, FolderPlus, GitBranch, Info} from '@lucide/vue'
import Modal from './Modal.vue'
defineProps<{current?:string; busy:boolean; error:string}>()
const emit=defineEmits<{choose:[name?:string,url?:string];back:[];clear:[];about:[]}>()
const action=ref<'new'|'clone'>()
const name=ref(''),url=ref('')
function start(mode:'new'|'clone'){
  name.value=url.value=''
  emit('clear')
  action.value=mode
}
function close(){action.value=undefined;emit('clear')}
</script>
<template>
  <section class="picker" aria-label="选择本地知识库">
    <div class="logo"><img src="./cloud.svg" alt="">MyCloud</div>
    <div class="choose">
      <h1>本地知识库</h1>
      <p>打开一个 Markdown 目录，或从一篇新文章开始。</p>
      <div class="choices">
        <button class="primary" :disabled="busy" @click="emit('choose')"><FolderOpen/>打开知识库</button>
        <button :disabled="busy" @click="start('new')"><FolderPlus/>新建知识库</button>
      </div>
      <div class="more">
        <button :disabled="busy" @click="start('clone')"><GitBranch/>从 Git 克隆</button>
        <button :disabled="busy" @click="emit('about')"><Info/>关于 MyCloud</button>
      </div>
      <div class="feedback" aria-live="polite">
        <span v-if="busy">正在准备知识库…</span>
        <span v-else-if="error&&!action" role="alert">{{error}}</span>
      </div>
    </div>
    <button class="back" v-if="current" :disabled="busy" @click="emit('back')"><ArrowLeft/><span>返回「{{current}}」</span></button>
    <div v-else class="hint">本地写作无需网络，知识库中的文件可以直接使用。</div>
    <Modal v-if="action" :title="action==='clone'?'从 Git 克隆':'新建知识库'" :busy="busy" @close="close">
      <form @submit.prevent="emit('choose',name.trim(),action==='clone'?url.trim():undefined)">
        <template v-if="action==='clone'">
          <label for="remote-url">仓库地址</label>
          <input v-model="url" id="remote-url" placeholder="https://… 或 SSH 地址" autofocus required>
          <small>使用系统 Git 配置，请勿在地址中填写口令或令牌。</small>
        </template>
        <label for="new-library">本地目录名</label>
        <input v-model="name" id="new-library" :autofocus="action==='new'" placeholder="例如：我的笔记" required>
        <small>下一步选择存放位置，在其中新建此目录。</small>
        <div v-if="error" role="alert">{{error}}</div>
        <div class="row">
          <button type="button" :disabled="busy" @click="close">取消</button>
          <button class="primary" :disabled="busy||!name.trim()||action==='clone'&&!url.trim()">{{busy?'处理中…':'选择存放位置'}}</button>
        </div>
      </form>
    </Modal>
    <svg class="landscape" viewBox="0 0 860 740" preserveAspectRatio="xMaxYMid slice" aria-hidden="true">
      <defs>
        <linearGradient id="mist" x2="0" y2="1">
          <stop stop-color="#88b6ac"/><stop offset="1" stop-color="#edf3e9"/>
        </linearGradient>
        <linearGradient id="rock" x2=".15" y2="1">
          <stop stop-color="#30796f"/><stop offset="1" stop-color="#c6dcd0"/>
        </linearGradient>
        <linearGradient id="veil" x2="1" y2="0">
          <stop stop-color="var(--mc-paper)"/><stop offset="1" stop-color="var(--mc-paper)" stop-opacity="0"/>
        </linearGradient>
      </defs>
      <circle cx="613" cy="223" r="48" fill="#e9ac78" opacity=".79"/>
      <path d="M0 493 268 393 343 363 380 367 445 316 471 307 518 269 546 283 568 314 648 278 704 240 763 272 804 266 860 205V528H0Z" fill="url(#mist)" opacity=".45"/>
      <path d="M0 542 215 465 284 416 351 420 412 384 463 376 491 354 529 364 574 347 625 367 695 301 709 306 749 266 778 257 833 187 860 178V523H0Z" fill="url(#mist)"/>
      <path d="M0 598 90 553 120 549 173 512 226 493 246 498 284 476 321 472 366 450 409 451 449 421 475 411 518 382 547 383 568 367 609 385 621 402 670 417 741 413 860 424V603Q670 619 425 598T0 623Z" fill="url(#rock)" opacity=".56"/>
      <path d="M860 284 820 297 799 320 757 338 728 400 699 404 652 456 574 484 481 510 389 546 436 553 591 555 751 581 860 585Z" fill="url(#rock)"/>
      <path d="M0 732 221 633 320 597 416 590 484 572 579 576 696 561 753 520 778 520 826 491 860 484V744H0Z" fill="url(#rock)" opacity=".6"/>
      <path d="M860 532Q799 550 737 599T580 656Q480 675 412 740H860Z" fill="#2c6d65" opacity=".75"/>
      <path d="M432 239q9 -2 15 6 6 -13 21 -12m-68 29q8 -1 11 5 6 -10 15 -9m66 -50q7 0 10 5 6 -10 15 -9"
        fill="none" stroke="#375e5a" stroke-width="2.3" stroke-linecap="round"/>
      <path d="M0 0H570V740H0Z" fill="url(#veil)"/>
    </svg>
  </section>
</template>

<style scoped>
.picker {
  width:100%; height:100%; position:relative; isolation:isolate; overflow:hidden;
  display:flex; align-items:center; padding-left:9%; background:var(--mc-paper); color:var(--mc-ink);
}
.landscape { position:absolute; z-index:-1; top:0; right:0; width:76%; height:100%; pointer-events:none }
.logo,.choices { display:flex; align-items:center; gap:12px }
.logo { position:absolute; top:7%; font-size:23px; font-weight:650; letter-spacing:-.7px; color:var(--mc-accent) }
.logo img { width:34px }
.choose { padding-top:26px }
h1 { font-size:clamp(36px,4vw,52px); margin:0; font-weight:630; letter-spacing:.03em }
p { margin:14px 0 32px; font-size:15px; color:var(--mc-muted) }
.choices button { height:44px; padding:0 22px; border-radius:8px; font-size:15px }
.choices button:not(.primary) { background:#ffffffd9; border:1px solid #c8d7d3 }
.choices button:not(.primary):hover { background:var(--mc-side) }
.choices button.primary:hover:not(:disabled) { background:#0b554e }
.more { display:flex; gap:20px; margin-top:15px }
.more button,.back { padding-inline:0; color:var(--mc-accent); font-size:13px }
.more button:hover:not(:disabled),.back:hover:not(:disabled) { background:transparent; text-decoration:underline; text-underline-offset:4px }
.more svg { width:16px }
.back,.hint { position:absolute; bottom:7%; max-width:63% }
.back span { overflow:hidden; text-overflow:ellipsis }
.hint,.feedback { color:var(--mc-muted); font-size:13px }
.feedback { margin-top:8px; max-width:400px; min-height:42px; line-height:1.6; overflow-wrap:anywhere }
.feedback [role=alert] { color:#a8432a }
@media (max-width:1000px) {
  .landscape { width:60%; mask-image:linear-gradient(90deg,transparent,#000 62%) }
  .picker { padding-left:6% }
  .more { gap:14px }
}
</style>
