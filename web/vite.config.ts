import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The read API. Vite proxies in development so the app is same-origin in both
// places and no CORS handling is needed anywhere.
//
// The proxy used to attach the bearer token, which made development the one
// place the authenticated path was never exercised. It does not any more: the
// console asks for the token and holds it for the tab (`src/data/token.ts`),
// here and in production alike, so there is one path and it is the one that
// gets used. Paste whatever `CONTROL_API_TOKEN` the service was started with.
//
// A token is still never compiled into the bundle, which is the rule this was
// always protecting: a token in client JavaScript is a token published to
// anyone who opens the page.
//
// What is still not built is a sign-in. The control API ships one shared token
// and records one actor in `control_audit`; per-user identity, revocation and a
// trail that names a person are ahead of this, and the gate says so on screen
// rather than implying otherwise.
export default defineConfig({
  plugins: [react()],
  build: { outDir: "dist" },
  server: {
    proxy: {
      "/v1": {
        target: "http://127.0.0.1:9105",
        changeOrigin: false,
      },
    },
  },
});
