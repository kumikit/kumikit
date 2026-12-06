import { svelte } from '@sveltejs/vite-plugin-svelte';
import { defineConfig } from 'vite';

// One ES module and one stylesheet; the panel's CSP allows nothing inline.
export default defineConfig({
  plugins: [svelte()],
  build: {
    lib: { entry: 'src/main.ts', formats: ['es'], fileName: () => 'main.js', cssFileName: 'style' },
    outDir: 'package/dist',
    emptyOutDir: true,
    target: 'es2022',
    reportCompressedSize: false,
  },
});
