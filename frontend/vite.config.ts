import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    proxy: { "/api": process.env.NANOPANEL_API ?? "http://127.0.0.1:8443" },
  },
  build: {
    target: "es2022",
    chunkSizeWarningLimit: 500,
  },
});
