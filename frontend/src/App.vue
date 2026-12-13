<script setup lang="ts">
import { defineAsyncComponent, onMounted, ref, watch } from 'vue'
import { QSpinner } from 'quasar'
import { account, checkSession, login } from './access'
import Login from './Login.vue'

const Workspace = defineAsyncComponent(() => import('./Workspace.vue'))
const starting = ref(true)
const busy = ref(false)
const reauth = ref(false)
const error = ref('')

watch(account, active => {
  if (active) reauth.value = true
})

async function submit(username: string, password: string) {
  busy.value = true
  error.value = ''
  try {
    await login(username,password)
  } catch (e) {
    error.value = e instanceof Error && e.name === 'Error' ? e.message : '无法连接服务，请稍后再试。'
  } finally {
    busy.value = false
  }
}

onMounted(async () => {
  try {
    await checkSession()
  } catch {
    error.value = '无法连接服务，请检查网络后重新登录。'
  } finally {
    starting.value = false
  }
  // An unreachable server is not proof that a session has expired.
  document.addEventListener('visibilitychange', () => {
    if (account.value && document.visibilityState === 'visible') void checkSession().catch(() => {})
  })
})
</script>

<template>
  <div v-if="starting" class="connecting"><QSpinner size="32px"/>正在连接工作区</div>
  <Login v-else-if="!account" :busy="busy" :error="error" :reauth="reauth" @login="submit"/>
  <KeepAlive>
    <Workspace v-if="account" />
  </KeepAlive>
</template>

<style scoped>
.connecting { height: 100dvh; display: flex; align-items: center; justify-content: center; gap: 12px; color: var(--accent) }
</style>
