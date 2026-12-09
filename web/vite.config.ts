import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The read API. Vite proxies in development so the app is same-origin in both
// places and no CORS handling is needed anywhere.
//
// The proxy also attaches the bearer token, which is a development
// arrangement and not an auth story. The console has no sign-in: there is
// nobody to sign in as until the control API (I6) brings users with it. Until
// then the token lives in the developer's shell, never in the bundle — a
// token compiled into client JavaScript is a token published to anyone who
// opens the page.
//
// In production the console is served by something that holds the token and
// forwards the call, or by the API itself. Not decided yet, and deliberately
// not decided here: whatever does it is the same thing that will terminate a
// session, and that is an I6 question.
const token = process.env.CONTROL_API_TOKEN ?? "local-development-token";

export default defineConfig({
  plugins: [react()],
  build: { outDir: "dist" },
  server: {
    proxy: {
      "/v1": {
        target: "http://127.0.0.1:9105",
        changeOrigin: false,
        configure: (proxy) => {
          proxy.on("proxyReq", (req) => {
            req.setHeader("authorization", `Bearer ${token}`);
          });
        },
      },
    },
  },
});
