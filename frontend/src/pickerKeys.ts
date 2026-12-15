import { nextTick, ref, type ComputedRef } from 'vue'

// Both pickers keep focus in the text input. Only global search can accept
// Enter while results are still loading; the caller owns that decision.
export function usePickerKeys<T>(rows:ComputedRef<T[]>, enter:(row:T|undefined)=>void) {
  const list = ref<HTMLElement>()
  const selected = ref(0)

  function resetSelection() {
    selected.value = 0
    list.value?.scrollTo(0,0)
  }

  function revealSelection() {
    list.value?.querySelector('[aria-selected=true]')?.scrollIntoView({block:'nearest'})
  }

  async function onKey(event:KeyboardEvent) {
    if (event.isComposing || event.keyCode===229) return
    if (event.key==='Enter') {
      event.preventDefault()
      enter(rows.value[selected.value])
      return
    }
    if (event.key!=='ArrowUp' && event.key!=='ArrowDown') return
    const count = rows.value.length
    if (!count) return
    event.preventDefault()
    selected.value = (selected.value + (event.key==='ArrowDown' ? 1 : -1) + count) % count
    await nextTick()
    revealSelection()
  }

  return {list,selected,resetSelection,revealSelection,onKey}
}
