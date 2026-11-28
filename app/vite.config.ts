import { defineConfig } from "vite";

// Tauri için sabit port; dev sunucusu başka porta kaçmamalı.
export default defineConfig({
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: {
    target: "es2021",
    outDir: "dist",
  },
});
