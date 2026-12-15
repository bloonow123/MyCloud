import { createApp } from 'vue'
import { Quasar } from 'quasar'
import 'quasar/dist/quasar.css'
import 'katex/dist/katex.min.css'
import '../style.css'
import './theme.css'
import Desktop from './Desktop.vue'

createApp(Desktop).use(Quasar).mount('#app')
