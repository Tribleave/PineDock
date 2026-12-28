import { defineConfig, type Plugin } from 'vite';
import vue from '@vitejs/plugin-vue';
import { readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';

// Keep the viewer fully local. Only load it after the user opens a PDF.
// Ship the CMaps, standard fonts and JS image decoders, without a PDF scripting engine.
function pdfResources(): Plugin {
  const base = fileURLToPath(new URL('./node_modules/pdfjs-dist/', import.meta.url));
  const files = new Map([
    ['pdfjs/pdf.js', 'legacy/build/pdf.min.mjs'],
    ['pdfjs/worker.js', 'legacy/build/pdf.worker.min.mjs'],
  ]);
  for (const folder of ['cmaps', 'standard_fonts', 'wasm', 'iccs']) {
    for (const name of readdirSync(join(base, folder))) {
      if (name.startsWith('LICENSE') || (folder === 'wasm' && !name.endsWith('_nowasm_fallback.js')))
        continue;
      files.set('pdfjs/' + folder + '/' + name, folder + '/' + name);
    }
  }
  return {
    name: 'pinedock-pdf',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const file = files.get(req.url?.split('?')[0].slice(1) ?? '');
        if (!file) return next();
        res.setHeader(
          'Content-Type',
          file.endsWith('js') ? 'text/javascript' : 'application/octet-stream',
        );
        res.end(readFileSync(join(base, file)));
      });
    },
    generateBundle() {
      for (const [fileName, path] of files)
        this.emitFile({ type: 'asset', fileName, source: readFileSync(join(base, path)) });
    },
  };
}

export default defineConfig({
  plugins: [vue(), pdfResources()],
  build: { target: 'safari15', sourcemap: false },
  server: { host: '127.0.0.1', strictPort: true },
});
