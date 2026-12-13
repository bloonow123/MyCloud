<script setup lang="ts">
import { ref } from 'vue'
import { BookOpenText, CircleAlert, CodeXml, Eye, EyeOff, LockKeyhole, UserRound } from '@lucide/vue'

const props = defineProps<{ busy: boolean; error: string; reauth: boolean }>()
const emit = defineEmits<{ login: [username: string, password: string] }>()
const reveal = ref(false)

function submit(event: SubmitEvent) {
  if (props.busy) return
  const data = new FormData(event.currentTarget as HTMLFormElement)
  reveal.value = false
  emit('login', String(data.get('username')), String(data.get('password')))
}
</script>

<template>
  <div class="entry">
    <div class="login-box">
      <div class="cover">
        <div class="wordmark"><img src="/static/cloud.svg" alt="">MyCloud</div>
        <svg class="constellation" viewBox="0 0 500 448" fill="none" aria-hidden="true">
          <defs>
            <pattern id="dots" width="23" height="23" patternUnits="userSpaceOnUse">
              <circle cx="3" cy="3" r="1" fill="#628cd3" opacity=".24"/>
            </pattern>
            <radialGradient id="halo">
              <stop stop-color="#92b6ff" stop-opacity=".55"/>
              <stop offset="1" stop-color="#92b6ff" stop-opacity="0"/>
            </radialGradient>
          </defs>
          <rect width="500" height="448" fill="url(#dots)"/>
          <circle cx="239" cy="209" r="155" fill="url(#halo)"/>
          <g stroke="#7299df" stroke-width="1.2" stroke-dasharray="3 6" opacity=".62">
            <ellipse cx="237" cy="215" rx="196" ry="118" transform="rotate(-26 237 215)"/>
            <ellipse cx="239" cy="214" rx="178" ry="150" transform="rotate(42 239 214)"/>
          </g>
          <g stroke="#85a9eb" stroke-width="1.4">
            <path d="M-10 228 54 195 113 115 175 61 225 104 239 209 154 220 54 195 78 292 140 315 154 220 113 115 225 104 299 77 360 115 397 57 514 96"/>
            <path d="M299 77 309 178 360 115 426 209 504 164M309 178 426 209 398 261 361 322 273 347 209 284 239 209 309 178 323 251 398 261 466 345 361 322 323 251 209 284 140 315 273 347 248 409 103 460"/>
            <path d="M113 115Q208 114 239 209T361 322M140 315Q155 235 239 209T360 115" stroke="#4579df" stroke-width="2"/>
          </g>
          <g stroke="#f4f8ff" stroke-width="2">
            <g fill="#739cea">
              <circle cx="54" cy="195" r="6"/><circle cx="175" cy="61" r="5"/>
              <circle cx="225" cy="104" r="8"/><circle cx="154" cy="220" r="6"/>
              <circle cx="78" cy="292" r="5"/><circle cx="209" cy="284" r="8"/>
              <circle cx="248" cy="409" r="5"/><circle cx="273" cy="347" r="6"/>
            </g>
            <g fill="#40adad">
              <circle cx="299" cy="77" r="6"/><circle cx="309" cy="178" r="8"/>
              <circle cx="397" cy="57" r="5"/><circle cx="426" cy="209" r="6"/>
            </g>
            <g fill="#8b81dc">
              <circle cx="398" cy="261" r="6"/><circle cx="466" cy="345" r="5"/>
              <circle cx="323" cy="251" r="7"/>
            </g>
          </g>
          <g fill="#fff" stroke="#cadcf9" stroke-width="1.5">
            <circle cx="113" cy="115" r="24"/><circle cx="140" cy="315" r="20"/>
            <circle cx="360" cy="115" r="24"/><circle cx="361" cy="322" r="25"/>
          </g>
          <g text-anchor="middle" font-family="Georgia, serif" font-size="27" fill="#366cd0">
            <text x="113" y="123">∑</text><text x="140" y="323">π</text>
            <text x="361" y="329" fill="#7762cc" font-size="20" font-style="italic">f(x)</text>
          </g>
          <CodeXml x="348" y="103" color="#138b93" :size="24"/>
          <circle cx="239" cy="209" r="48" fill="#ffffff70"/>
          <circle cx="239" cy="209" r="38" fill="#3266df" stroke="white" stroke-width="3"/>
          <BookOpenText x="221" y="191" color="white" :size="36" :stroke-width="1.7"/>
        </svg>
      </div>

      <form method="post" aria-labelledby="login-heading" :aria-busy="busy" @submit.prevent="submit">
        <h1 id="login-heading">{{ reauth ? '请重新登录' : '欢迎回来' }}</h1>
        <p class="intro" :role="reauth ? 'status' : undefined">{{ reauth
          ? '登录已过期，编辑内容仍保留在当前页面。'
          : '登录你的个人知识库。' }}</p>
        <label for="username">用户名</label>
        <div class="field">
          <UserRound aria-hidden="true"/>
          <input id="username" name="username" type="text" placeholder="请输入用户名"
            autocomplete="username" autocapitalize="none" spellcheck="false" required :readonly="busy">
        </div>
        <label for="password">密码</label>
        <div class="field">
          <LockKeyhole aria-hidden="true"/>
          <input id="password" name="password" :type="reveal ? 'text' : 'password'"
            autocomplete="current-password" placeholder="请输入密码" required :readonly="busy">
          <button type="button" class="reveal" :aria-label="reveal ? '隐藏密码' : '显示密码'"
            :disabled="busy" @click="reveal = !reveal">
            <component :is="reveal ? EyeOff : Eye" aria-hidden="true"/>
          </button>
        </div>
        <p v-if="error" class="error" role="alert"><CircleAlert aria-hidden="true"/>{{ error }}</p>
        <button class="submit" type="submit" :disabled="busy">{{ busy ? '正在登录…' : '登录' }}</button>
      </form>
    </div>
  </div>
</template>

<style scoped>
.entry {
  display: flex;
  padding: 32px;
  height: 100dvh;
  overflow: auto;
  color: var(--ink, #202838);
  background: radial-gradient(ellipse at 16% 10%, #eaf1ff, transparent 58%), #f6f8fc;
}
.login-box {
  display: grid;
  grid-template-columns: 1.05fr 1fr;
  width: min(948px, 100%);
  margin: auto;
  border: 1px solid #dfe7f4;
  border-radius: 22px;
  background: white;
  box-shadow: 0 20px 65px #183f7710, 0 2px 8px #183f7706;
  overflow: hidden;
}
.cover {
  display: flex;
  flex-direction: column;
  background: linear-gradient(145deg, #f1f6ff, #e6efff 55%, #eef7ff);
}
.wordmark {
  display: flex;
  align-items: center;
  gap: 11px;
  margin: 38px 0 0 40px;
  font-size: 23px;
  font-weight: 650;
  letter-spacing: -.65px;
}
.wordmark img { width: 34px; height: 34px }
.constellation { width: 100%; margin: auto 0; mask-image: linear-gradient(transparent, black 15%, black 80%, transparent) }
.constellation :deep(.lucide) { width: 24px; height: 24px }
.constellation :deep(.lucide-book-open-text) { width: 36px; height: 36px }
form { width: 100%; max-width: 446px; padding: 60px clamp(35px, 5vw, 60px); margin: auto }
h1 { margin: 0; font-size: 28px; font-weight: 650; line-height: 1.45; letter-spacing: 0 }
.intro { margin: 7px 0 31px; color: #66738a; line-height: 1.7 }
label { display: block; margin-bottom: 8px; font-weight: 550; line-height: 1.5 }
.field {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 0 13px;
  height: 46px;
  border-radius: 9px;
  border: 1px solid #d4dce9;
  color: #75849c;
}
.field + label { margin-top: 21px }
.field:focus-within { border-color: #5281ea; box-shadow: 0 0 0 3px #2764dc15; color: var(--accent, #2861d9) }
.field svg { width: 18px; height: 18px; flex-shrink: 0 }
input { flex: 1; width: 0; min-width: 0; height: 100%; background: none; color: var(--ink, #202838); border: none; outline: none; padding: 0 }
input::placeholder { color: #8b97ab }
input::-ms-reveal { display: none }
.reveal { width: 34px; margin-right: -8px; padding: 0; color: #65748b }
.error { display: flex; align-items: baseline; gap: 7px; margin: 14px 0 0; color: #ad3232; font-size: 13px; line-height: 1.6 }
.error svg { align-self: flex-start; margin-top: 2px; flex-shrink: 0 }
.submit {
  width: 100%;
  height: 46px;
  margin-top: 30px;
  border-radius: 9px;
  background: var(--accent, #2861d9);
  color: white;
  font-size: 16px;
  font-weight: 550;
}
.submit:hover:not(:disabled) { color: white; background: #1a50be }
.submit:disabled { cursor: progress }
.error + .submit { margin-top: 18px }
@media (max-width: 740px) {
  .entry { padding: 18px }
  .login-box { display: block; max-width: 410px }
  .cover { background: white }
  .wordmark { margin: 32px 30px 0 }
  .constellation { display: none }
  form { padding: 36px 30px 40px }
  input { font-size: 16px }
}
</style>
