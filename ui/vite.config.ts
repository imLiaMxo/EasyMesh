import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  plugins: [svelte({ configFile: false })],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  preview: { port: 4173, strictPort: true },
  // WebView2 keeps itself up to date; this is the first version with light-dark().
  build: { target: 'chrome123' },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
});
