import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'

export default defineConfig(({mode})=>({
  root: mode==='desktop' ? 'desktop' : '.',
  publicDir: mode==='desktop' ? '../public' : 'public',
  plugins: [vue()],
  build: {
    outDir: mode==='desktop' ? '../dist-desktop' : 'dist',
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
}))
