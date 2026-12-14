import { onActivated, onDeactivated, onMounted, onUnmounted, watch } from 'vue'
import { account, authorized } from './access'
import { desktopCall, desktopLibrary } from './desktop/api'

const minimum = 1000
const heartbeat = 15_000
const idle = 60_000

export function useVisits(current: () => string | undefined, kind?: 'point') {
  const source = crypto.randomUUID()
  let sequence = 0
  let mounted = false
  let id: string | undefined
  let library: string | undefined
  let timer: number | undefined
  let started = 0
  let reported = 0
  let lastInput = 0

  function report(now: number) {
    const end = Math.min(now, lastInput + idle)
    const elapsedMs = Math.min(idle, Math.floor(end - reported))
    if (!id || !library || end - started < minimum || elapsedMs < 1) return
    reported = end
    // No offline queue or retry: estimates must never hold up a save or a switch.
    const data = { library, kind, id, source, sequence: ++sequence, elapsedMs }
    if (desktopLibrary.value) {
      void desktopCall(library,'visit',data).catch(()=>{})
      return
    }
    if (account.value?.library!==library) return
    void authorized('/api/visits', {
      method:'POST', headers:{'Content-Type':'application/json'},
      body:JSON.stringify(data), keepalive:true,
    }).catch(() => {})
  }

  function stop() {
    window.clearTimeout(timer)
    report(performance.now())
    id = undefined
  }

  function begin(now: number) {
    started = reported = lastInput = now
    window.clearTimeout(timer)
    timer = window.setTimeout(tick, minimum)
  }

  function tick() {
    if (!id || document.hidden || !document.hasFocus()) return stop()
    const now = performance.now()
    report(now)
    if (now - lastInput < idle) {
      timer = window.setTimeout(tick, now - started < minimum ? minimum : heartbeat)
    }
  }

  function activity() {
    if (!id) return
    const now = performance.now()
    if (now - lastInput >= idle) {
      report(now)
      begin(now)
    } else lastInput = now
  }

  function sync() {
    const currentLibrary=desktopLibrary.value || account.value?.library
    const next = mounted && currentLibrary && !document.hidden && document.hasFocus() ? current() : undefined
    if (next === id && library===currentLibrary) return
    stop()
    library=currentLibrary
    id = next
    if (id) begin(performance.now())
  }

  const inputs = ['keydown', 'pointerdown', 'wheel', 'touchstart', 'scroll']
  watch([account,desktopLibrary,current], sync)
  onMounted(() => {
    mounted = true
    window.addEventListener('focus',sync)
    window.addEventListener('blur',stop)
    document.addEventListener('visibilitychange',sync)
    window.addEventListener('pagehide',stop)
    window.addEventListener('pageshow',sync)
    for (const name of inputs) document.addEventListener(name, activity, {capture:true, passive:true})
    sync()
  })
  onActivated(() => { mounted = true; sync() })
  onDeactivated(() => { mounted = false; stop() })
  onUnmounted(() => {
    stop()
    window.removeEventListener('focus',sync)
    window.removeEventListener('blur',stop)
    document.removeEventListener('visibilitychange',sync)
    window.removeEventListener('pagehide',stop)
    window.removeEventListener('pageshow',sync)
    for (const name of inputs) document.removeEventListener(name, activity, true)
  })
}
