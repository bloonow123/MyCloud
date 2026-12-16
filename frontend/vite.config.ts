import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  root: 'desktop',
  publicDir: '../public',
  plugins: [vue()],
  build: {
    outDir: '../dist-desktop',
    emptyOutDir: true,
    assetsDir: 'static',
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: 'math', test: /node_modules[/\\]katex[/\\]/ },
            { name: 'syntax', test: /node_modules[/\\]@lezer[/\\]/ },
            { name: 'editor', test: /node_modules[/\\]@codemirror[/\\]/ },
          ],
        },
      },
    },
  },
})
