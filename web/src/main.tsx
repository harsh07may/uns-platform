import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
// Bundled, not fetched: a plant network often has no way out to a font server.
import "@fontsource-variable/inter/index.css";
import "@fontsource-variable/jetbrains-mono/index.css";
import "@fontsource/poppins/600.css";
import "./styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
