import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [svelte(), tailwindcss()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 1460,
    strictPort: true,
  },
  envPrefix: ["VITE_", "TAURI_"],
});
