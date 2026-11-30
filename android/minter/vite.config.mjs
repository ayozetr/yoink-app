// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 Ayoze Torres
//
// Bundles main.js (+ bgutils-js) into one self-contained IIFE the Android app's
// offscreen WebView loads as a single asset (no module resolution). Run from this
// directory:
//
//   npm install && npm run build
//
// Output: ../app/src/main/assets/po_minter.js (committed; the WebView loads it).

import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { dirname } from "node:path";
import { defineConfig } from "vite";

const here = dirname(fileURLToPath(import.meta.url));

export default defineConfig({
  publicDir: false,
  build: {
    lib: {
      entry: resolve(here, "main.js"),
      formats: ["iife"],
      name: "YoinkMinter",
      fileName: () => "po_minter.js",
    },
    outDir: resolve(here, "../app/src/main/assets"),
    rollupOptions: { output: { inlineDynamicImports: true } },
    target: "esnext",
    minify: true,
    emptyOutDir: false,
  },
});
