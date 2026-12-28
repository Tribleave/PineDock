import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

export default defineConfig({
  plugins: [vue()],
  build: { target: "safari15", sourcemap: false },
  server: { host: "127.0.0.1", strictPort: true }
});
