// Builds the planner's schematic module (`npm run build:schematic`):
//
//   1. `cargo build -p schematic-wasm --release --target wasm32-unknown-unknown` (the target's feature set is in
//      schematic-rs/.cargo/config.toml; needs `rustup target add wasm32-unknown-unknown`);
//   2. binaryen's `wasm-opt -Oz` over it when `wasm-opt` is on the PATH (optional: the module works without it);
//   3. the result at public/schematic-io/schematic_io.wasm, which is committed, so the site builds without Rust.

import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = dirname(fileURLToPath(import.meta.url));
const BUILT = join(ROOT, "target", "wasm32-unknown-unknown", "release", "schematic_wasm.wasm");
const OUT_DIR = join(ROOT, "..", "public", "schematic-io");
const OUT = join(OUT_DIR, "schematic_io.wasm");

/** The wasm features the module is built with (rustc's wasm32 defaults plus .cargo/config.toml), for wasm-opt. */
const FEATURES = ["--enable-bulk-memory", "--enable-bulk-memory-opt", "--enable-multivalue", "--enable-mutable-globals",
  "--enable-nontrapping-float-to-int", "--enable-reference-types", "--enable-sign-ext", "--enable-simd",
  "--enable-tail-call", "--enable-extended-const"];

execFileSync("cargo", ["build", "-p", "schematic-wasm", "--release", "--target", "wasm32-unknown-unknown"], {
  cwd: ROOT,
  stdio: "inherit",
});

mkdirSync(OUT_DIR, { recursive: true });
const hasWasmOpt = spawnSync("wasm-opt", ["--version"], { stdio: "ignore" }).status === 0;
if (hasWasmOpt) {
  execFileSync("wasm-opt", ["-Oz", ...FEATURES, BUILT, "-o", OUT], { stdio: "inherit" });
} else {
  console.log("wasm-opt not found; copying the module unoptimized.");
  copyFileSync(BUILT, OUT);
}
console.log(`Wrote ${OUT} (${(statSync(OUT).size / 1024).toFixed(0)} KiB)`);
