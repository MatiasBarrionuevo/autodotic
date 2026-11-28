import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed dev port and must see Rust-side errors in the terminal.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: { port: 5173, strictPort: true },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  test: { environment: "jsdom", setupFiles: ["./src/test-setup.ts"], restoreMocks: true },
  build: { target: "safari15", outDir: "dist" },
});
