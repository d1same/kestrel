import fs from 'node:fs';
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// Fix Vite/Rollup path corruption on Windows mapped SMB drives whose UNC share contains spaces.
if (process.platform === 'win32') {
  try {
    const cwd = process.cwd();
    const native = fs.realpathSync.native(cwd);
    if (/^[A-Za-z]:\\/.test(cwd) && native.startsWith('\\\\')) {
      (fs.realpathSync as unknown as { native: typeof fs.realpathSync }).native = fs.realpathSync;
    }
  } catch {
    // ignore
  }
}

export default defineConfig({
  plugins: [react(), tailwindcss()],
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (!id.includes('node_modules')) return undefined;
          if (id.includes('@xterm')) return 'vendor-xterm';
          if (id.includes('@noble')) return 'vendor-crypto';
          if (id.includes('lucide-react')) return 'vendor-icons';
          if (id.includes('react-dom') || id.includes('/react/') || id.includes('\\react\\')) {
            return 'vendor-react';
          }
          return undefined;
        },
      },
    },
  },
  server: {
    port: 5173,
    proxy: {
      '/api': 'http://127.0.0.1:8443',
      '/ws': {
        target: 'ws://127.0.0.1:8443',
        ws: true,
      },
    },
  },
});
