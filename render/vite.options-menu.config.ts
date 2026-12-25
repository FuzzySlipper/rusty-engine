import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

const renderRoot = new URL('./', import.meta.url);

/**
 * Build the options menu as one import-closed ES module that
 * the runtime pack serves at `engine/options-menu/index.js`.
 */
export default defineConfig({
  build: {
    emptyOutDir: true,
    lib: {
      entry: fileURLToPath(new URL('packages/options-menu/src/index.ts', renderRoot)),
      formats: ['es'],
      fileName: () => 'index.js',
    },
    minify: 'oxc',
    outDir: fileURLToPath(new URL('artifacts/options-menu', renderRoot)),
    sourcemap: false,
    target: 'es2022',
  },
});
