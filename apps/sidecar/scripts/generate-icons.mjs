import { spawnSync } from "node:child_process";
import { copyFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = new URL("../", import.meta.url);
const result = spawnSync(
  process.execPath,
  [
    fileURLToPath(new URL("node_modules/@tauri-apps/cli/tauri.js", root)),
    "icon",
    "app-icon.png",
    "--output",
    "src-tauri/icons",
    "--ios-color",
    "#FBF5ED",
  ],
  { cwd: fileURLToPath(root), stdio: "inherit" },
);
if (result.error) throw result.error;
if (result.status !== 0) process.exit(result.status ?? 1);

// Share a high-resolution source between the title bar and the 32px bubble
// image, including displays with a device pixel ratio greater than one.
copyFileSync(
  new URL("src-tauri/icons/128x128.png", root),
  new URL("src/assets/icon.png", root),
);
