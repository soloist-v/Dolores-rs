import test, { before, after } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "playwright";
import init, { Engine } from "../../../target/browser-mcp/wasm/dolores_browser_wasm.js";

const source = await readFile(new URL("../../../crates/dolores-browser/src/dom-port.js", import.meta.url), "utf8");
const unwrap = text => {
  const result = JSON.parse(text);
  if (!result.ok) throw Object.assign(new Error(result.error.message), result.error);
  return result.value;
};
let browser;
before(async () => {
  await init({ module_or_path: await readFile(new URL("../../../target/browser-mcp/wasm/dolores_browser_wasm_bg.wasm", import.meta.url)) });
  browser = await chromium.launch({ headless: true });
});
after(async () => { await browser?.close(); });
async function fixture(t, html) {
  const page = await browser.newPage();
  const engine = new Engine();
  t.after(async () => { engine.free(); await page.close(); });
  await page.setContent(html);
  await page.addScriptTag({ content: source.replace("export function", "function") + ";window.port = createDomPort();" });
  const documentId = await page.evaluate(() => port.documentId);
  const prepare = operation => unwrap(engine.prepare(documentId, JSON.stringify(operation)));
  const perform = operation => page.evaluate(operation => {
    try { return { value: port.perform(operation) }; }
    catch (error) { return { error: error.code }; }
  }, prepare(operation));
  const wait = async (locator, state) => (await perform({action:"wait", locator, state})).value.matched;
  return { page, engine, prepare, perform, wait };
}

test("wait checks all CSS and text matches, including hidden duplicates", async t => {
  const {page, wait} = await fixture(t, '<div class="loading" hidden>Loading...</div><div class="loading" id="one">Loading...</div><div class="loading" id="two">Loading...</div>');
  for (const locator of ["text=Loading...", ".loading", "css=.loading"]) {
    assert.equal(await wait(locator, "visible"), true);
    assert.equal(await wait(locator, "hidden"), false);
  }
  await page.locator("#one").evaluate(element => element.remove());
  assert.equal(await wait("text=Loading...", "hidden"), false);
  await page.locator("#two").evaluate(element => element.hidden = true);
  for (const locator of ["text=Loading...", ".loading"]) {
    assert.equal(await wait(locator, "hidden"), true);
    assert.equal(await wait(locator, "attached"), true);
    assert.equal(await wait(locator, "detached"), false);
  }
  await page.locator(".loading").evaluateAll(elements => elements.forEach(element => element.remove()));
  assert.equal(await wait("text=Loading...", "detached"), true);
});

test("text locators normalize whitespace and support quoted Unicode without selector interpolation", async t => {
  const {page, wait, perform, prepare, engine} = await fixture(t, `<button id="save"> 保存   中文 "value" </button><div>Loading<span>...</span></div>`);
  assert.equal(await wait('text="保存 中文 \\"value\\""', "visible"), true);
  assert.equal(await wait('text="loading..."', "visible"), false);
  assert.equal(await wait("text=LOADING...", "visible"), true);
  await page.locator("#save").evaluate(element => element.onclick = () => element.dataset.clicked = "yes");
  assert.equal((await perform({action:"click",locator:'text="保存 中文 \\"value\\""'})).error, undefined);
  assert.equal(await page.locator("#save").getAttribute("data-clicked"), "yes");
  const operation = {action:"read",locator:'text="保存 中文 \\"value\\""',format:"text"};
  const raw = await page.evaluate(operation => port.collect(operation), prepare(operation));
  const observation = unwrap(engine.observe(JSON.stringify(raw), JSON.stringify(operation)));
  assert.match(observation.value, /保存\s+中文/);
});

test("negative text waits observe live text changes and ignore script/style contents", async t => {
  const {page, wait} = await fixture(t, '<div id="status">Loading...</div><script>"Loading..."</script><style>/* Loading... */</style>');
  assert.equal(await wait("text=Loading...", "hidden"), false);
  await page.locator("#status").evaluate(element => element.textContent = "Complete");
  assert.equal(await wait("text=Loading...", "hidden"), true);
  assert.equal(await wait("text=Loading...", "detached"), true);
});

test("text waits traverse shadow roots and do not let hidden children mask visible parent text", async t => {
  const {page, wait} = await fixture(t, '<div id="host"></div><div id="parent">Loading...<span hidden>Loading...</span></div>');
  await page.locator("#host").evaluate(element => element.attachShadow({mode:"open"}).innerHTML = '<span>Shadow loading</span>');
  assert.equal(await wait("text=Shadow loading", "visible"), true);
  await page.locator("#host").evaluate(element => element.style.opacity = "0");
  assert.equal(await wait("text=Shadow loading", "hidden"), true);
  assert.equal(await wait("text=Shadow loading", "attached"), true);
  assert.equal(await wait("text=Loading...", "hidden"), false);
  await page.locator("#parent").evaluate(element => element.style.visibility = "hidden");
  assert.equal(await wait("text=Loading...", "hidden"), true);
});

test("actions reject ambiguous text and waits preserve invalid CSS errors", async t => {
  const {perform} = await fixture(t, '<button>Save</button><button>Save</button>');
  assert.equal((await perform({action:"click",locator:"text=Save"})).error, "ambiguous_locator");
  assert.equal((await perform({action:"wait",locator:"[",state:"hidden"})).error, "invalid_selector");
});

test("negative reference waits succeed after removal while actions reject the stale node", async t => {
  const {page, engine, perform} = await fixture(t, '<button id="save">Save</button>');
  const raw = await page.evaluate(() => port.collect());
  const reference = unwrap(engine.observe(JSON.stringify(raw), JSON.stringify({action:"snapshot",format:"json",interactive:true}))).nodes[0].reference;
  await page.locator("#save").evaluate(element => element.outerHTML = '<button id="save">Save</button>');
  assert.equal((await perform({action:"wait",locator:reference,state:"detached"})).value.matched, true);
  assert.equal((await perform({action:"click",locator:reference})).error, "stale_ref");
});
