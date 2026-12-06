import { defineConfig } from 'vite';

// Tauri loads the dev server from a fixed address (tauri.conf.json -> build.devUrl).
// Two pages: the main window, and the terminal window opened for each SSH session.
export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true, host: '127.0.0.1', watch: { ignored: ['**/src-tauri/**', '**/target/**'] } },
  build: {
    target: 'es2022',
    outDir: 'dist',
    emptyOutDir: true,
    rollupOptions: { input: { main: 'index.html', terminal: 'terminal.html' } },
  },
});
