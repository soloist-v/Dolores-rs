// Tauri runs hooks before acquiring Cargo's build lock. Never launch a nested
// Cargo build from build.rs, where it would wait on that same lock.
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const args = ["xtask", "browser"];
const platform = process.env.TAURI_ENV_PLATFORM;
if (platform === "android" || platform === "ios") process.exit(0);
let target = process.env.TAURI_ENV_TARGET_TRIPLE;
if (!target && platform === "windows") {
  const arch = process.env.TAURI_ENV_ARCH;
  if (!["x86_64", "aarch64"].includes(arch)) {
    throw new Error(`Unsupported Windows browser host architecture: ${arch}`);
  }
  target = `${arch}-pc-windows-msvc`;
}
if (target) args.push("--target", target);
if (process.env.TAURI_ENV_DEBUG === "true") args.push("--debug");
if (process.env.CARGO_NET_OFFLINE === "true") args.push("--offline");
const result = spawnSync("cargo", args, {
  cwd: fileURLToPath(new URL("../../../", import.meta.url)),
  stdio: "inherit",
  env: process.env,
});
if (result.error) throw result.error;
process.exit(result.status ?? 1);
