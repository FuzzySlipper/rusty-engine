import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

const renderRoot = new URL('./', import.meta.url);

/**
 * Build the screen navigation as one import-closed ES module that
 * the runtime pack serves at `engine/screen-navigation/index.js`.
 */
export default defineConfig({
  build: {
    emptyOutDir: true,
    lib: {
      entry: fileURLToPath(new URL('packages/screen-navigation/src/index.ts', renderRoot)),
      formats: ['es'],
      fileName: () => 'index.js',
    },
    minify: 'oxc',
    outDir: fileURLToPath(new URL('artifacts/screen-navigation', renderRoot)),
    sourcemap: false,
    target: 'es2022',
  },
});
