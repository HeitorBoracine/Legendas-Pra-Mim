import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [react()],

  // Opções ajustadas para o Tauri, aplicadas em `tauri dev` e `tauri build`
  //
  // 1. impede o Vite de esconder os erros do Rust
  clearScreen: false,
  // 2. o Tauri espera uma porta fixa; falhar se ela não estiver disponível
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. o Vite não deve observar `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
