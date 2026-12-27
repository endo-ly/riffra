import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { fileURLToPath, URL } from 'node:url';

const webUser = process.env.RIFFRA_WEB_USER ?? '';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  publicDir: 'public-companion',
  build: {
    outDir: 'build/companion',
    emptyOutDir: true,
    assetsInlineLimit: 0,
    rollupOptions: {
      input: fileURLToPath(new URL('./companion.html', import.meta.url)),
    },
  },
  server: {
    port: 1430,
    strictPort: true,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:4820',
        changeOrigin: false,
        ws: true,
        configure(proxy) {
          const setHeaders = (request: { setHeader: (name: string, value: string) => void }) => {
            request.setHeader('Host', 'localhost:1430');
            request.setHeader('Tailscale-User-Login', webUser);
          };
          proxy.on('proxyReq', setHeaders);
          proxy.on('proxyReqWs', setHeaders);
        },
      },
    },
  },
  clearScreen: false,
});
