import assert from 'node:assert/strict'
import test from 'node:test'
import { computed } from 'vue'
import { usePickerKeys } from '../src/pickerKeys.ts'

test('search and reference pickers confirm the highlighted row and reset on filtering', async () => {
  const choices = []
  const picker = usePickerKeys(computed(()=>['甲','乙','丙']), row=>choices.push(row))
  const press = key=>picker.onKey({key,preventDefault(){}})
  await press('ArrowDown')
  await press('Enter')
  picker.resetSelection()
  await press('ArrowUp')
  await press('Enter')
  await press('ArrowDown')
  await press('Enter')
  assert.deepEqual(choices,['乙','丙','甲'])
})

test('IME candidate navigation and confirmation do not select a search or reference result', async () => {
  const picker = usePickerKeys(computed(()=>['甲','乙']), ()=>assert.fail('unexpected selection'))
  for (const state of [{isComposing:true},{keyCode:229}]) {
    for (const key of ['ArrowDown','Enter']) {
      await picker.onKey({...state,key,preventDefault(){assert.fail('IME owns this key')}})
    }
  }
  assert.equal(picker.selected.value,0)
})
