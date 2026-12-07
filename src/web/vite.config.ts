import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

// The build is embedded in the indexer by the Go package in src/server/web. Assets go under
// /static/, which the server keeps apart from /browse/ so they can't clash with a folder's name.
export default defineConfig({
  plugins: [svelte()],
  base: "/",
  build: {
    outDir: "../server/web/dist",
    emptyOutDir: true,
    assetsDir: "static",
  },
  server: {
    // `npm run dev` serves the app itself and passes /api to a running indexer. Point INDEXER at
    // its `listen` address if that isn't the default.
    proxy: { "/api": process.env.INDEXER ?? "http://127.0.0.1:8080" },
  },
});
