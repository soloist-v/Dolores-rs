import { readFile, writeFile, mkdir, readdir, cp, access } from "node:fs/promises";
import { dirname, extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const workspace = resolve(root, "../..");
const output = resolve(process.argv[2] ?? join(workspace, "dist/browser-mcp/extensions"));
const wasm = resolve(process.argv[3] ?? join(workspace, "target/browser-mcp/wasm"));
await access(join(wasm, "dolores_browser_wasm_bg.wasm"));

async function copySources(source, destination) {
  await mkdir(destination, { recursive: true });
  for (const entry of await readdir(source, { withFileTypes: true })) {
    const input = join(source, entry.name);
    if (entry.isDirectory()) await copySources(input, join(destination, entry.name));
    else if (extname(entry.name) === ".ts") {
      const result = ts.transpileModule(await readFile(input, "utf8"), { fileName: input, compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext } });
      await writeFile(join(destination, entry.name.replace(/\.ts$/, ".js")), result.outputText);
    } else await cp(input, join(destination, entry.name));
  }
}
for (const browser of ["chrome", "edge", "firefox"]) {
  const directory = join(output, browser);
  await copySources(join(root, "extension/src"), directory);
  // The source-tree re-export is for development only. Ship the canonical
  // standalone port so extension packages never import outside their root.
  await cp(join(workspace, "crates/dolores-browser/src/dom-port.js"), join(directory, "content/dom.js"));
  const manifest = JSON.parse(await readFile(join(root, "extension/manifests", browser + ".json"), "utf8"));
  if (browser !== "firefox") {
    if (!process.env.DOLORES_BROWSER_PUBLIC_KEY) throw new Error("Build with cargo xtask browser to supply the CRX signing identity");
    manifest.key = process.env.DOLORES_BROWSER_PUBLIC_KEY;
  }
  await writeFile(join(directory, "manifest.json"), JSON.stringify(manifest, null, 2) + "\n");
  await writeFile(join(directory, "config.js"), `export const browserKind = ${JSON.stringify(browser)};\n`);
  await mkdir(join(directory, "wasm"), { recursive: true });
  for (const name of ["dolores_browser_wasm.js", "dolores_browser_wasm_bg.wasm"]) await cp(join(wasm, name), join(directory, "wasm", name));
  await mkdir(join(directory, "icons"), { recursive: true });
  for (const size of [32, 128]) await cp(join(workspace, "apps/sidecar/src-tauri/icons", `${size}x${size}.png`), join(directory, "icons", `${size}.png`));
  console.log(`${browser}: ${directory}`);
}
