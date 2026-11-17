import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 5183, strictPort: true },
  build: {
    target: 'safari15',
    outDir: 'dist',
    rollupOptions: {
      input: {
        main: 'index.html',
        mini: 'mini.html',
        monitor: 'monitor.html',
      },
    },
  },
});
