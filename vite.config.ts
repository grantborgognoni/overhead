import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [
    sveltekit({
      // Tauri serves static files. The app is a single-page app.
      adapter: adapter({ fallback: 'index.html' }),
      preprocess: vitePreprocess(),
    }),
  ],
  // Tauri expects a fixed port and shows its own errors.
  clearScreen: false,
  server: {
    port: 5183,
    strictPort: true,
    watch: { ignored: ['**/src-tauri/**', '**/target/**'] },
  },
});
