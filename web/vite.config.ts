import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  plugins: [react()],
  build: { outDir: "dist" },
  // The read API. Vite proxies in development so the app is same-origin in
  // both places and no CORS handling is needed anywhere.
  server: { proxy: { "/v1": "http://127.0.0.1:9105" } },
});
