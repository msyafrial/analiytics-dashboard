import { defineConfig, type Plugin } from 'vite';
import tailwindcss from '@tailwindcss/vite';

function stripBundleComments(): Plugin {
  return {
    name: 'strip-bundle-comments',
    enforce: 'post',
    apply: 'build',
    generateBundle(_options, bundle) {
      for (const item of Object.values(bundle)) {
        if (item.type === 'asset' && item.fileName.endsWith('.css')) {
          const css = typeof item.source === 'string' ? item.source : Buffer.from(item.source).toString('utf8');
          item.source = css.replace(/\/\*[\s\S]*?\*\//g, '').trim();
        }
      }
    },
  };
}

export default defineConfig({
  plugins: [tailwindcss(), stripBundleComments()],
  build: {
    outDir: 'public/build',
    emptyOutDir: true,
    manifest: false,
    cssCodeSplit: false,
    minify: true,
    rollupOptions: {
      input: {
        app: 'resources/ts/app.ts',
      },
      output: {
        entryFileNames: 'app.js',
        chunkFileNames: '[name].js',
        assetFileNames: (info) => (info.names?.[0]?.endsWith('.css') ? 'app.css' : '[name][extname]'),
      },
    },
  },
});
