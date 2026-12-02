import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vitest/config';

// Unit tests for frontend logic. The app itself builds through vite.config.ts.
export default defineConfig({
  plugins: [svelte()],
  tsconfig: './tsconfig.test.json',
  test: {
    include: ['src/**/*.test.ts'],
    environment: 'node',
  },
});
