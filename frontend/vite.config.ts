import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  plugins: [vue()],
  build: {
    assetsDir: 'static',
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: 'math', test: /node_modules[/\\]katex[/\\]/ },
            { name: 'syntax', test: /node_modules[/\\]@lezer[/\\]/ },
          ],
        },
      },
    },
  },
})
