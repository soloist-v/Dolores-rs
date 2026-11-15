import { createDomPort } from "./dom.js";
import { api } from "../shared/browser.js";
import { errorData, failure, type Operation } from "../shared/protocol.js";

const port = createDomPort();
const running = new Map<string, AbortController>();

async function engine(method: string, ...args: any[]) {
  const response = await api.runtime.sendMessage({ channel: "dolores-page-engine", documentId: port.documentId, method, args });
  if (!response?.ok) failure(response?.error?.code ?? "browser_error", response?.error?.message ?? "Extension background is unavailable");
  return response.value;
}

async function execute(id: string, operation: Operation, timeout: number, files?: any[]) {
  operation = await engine("validate", JSON.stringify(operation));
  const controller = new AbortController();
  running.set(id, controller);
  const deadline = Date.now() + timeout;
  try {
    const prepared = await engine("prepare", JSON.stringify(operation));
    if (["snapshot", "query", "read"].includes(operation.action)) return await engine("observe", JSON.stringify(port.collect(prepared)), JSON.stringify(operation));
    if (["click", "fill", "type", "check", "select", "hover", "focus"].includes(operation.action)) await engine("actionability", JSON.stringify(port.state(prepared.locator)));
    if (operation.action === "drag") for (const locator of [prepared.source, prepared.destination]) await engine("actionability", JSON.stringify(port.state(locator)));
    const chord = operation.action === "press" ? await engine("key", operation.key) : undefined;
    do {
      if (controller.signal.aborted) throw Object.assign(new Error("Operation cancelled"), { code: "cancelled" });
      const value = await port.perform(prepared, chord, files);
      if (operation.action !== "wait" || value?.matched) return value;
      await new Promise(resolve => setTimeout(resolve, 50));
    } while (Date.now() < deadline);
    throw Object.assign(new Error("Wait condition timed out"), { code: "timeout" });
  } finally { running.delete(id); }
}

api.runtime.onMessage.addListener((message: any, _sender: any, respond: (value: any) => void) => {
  if (message?.channel !== "dolores-browser") return;
  if (message.ping) { respond({ ok: true, documentId: port.documentId }); return; }
  if (message.cancel) { running.get(message.id)?.abort(); respond({ ok: true }); return; }
  if (message.prepare) {
    engine("prepare", JSON.stringify(message.operation)).then(async prepared => {
      const state = port.state(prepared.locator);
      const point = await engine("actionability", JSON.stringify(state));
      respond({ ok: true, value: { ...point, operation: prepared, documentId: port.documentId } });
    }).catch(error => respond({ ok: false, error: errorData(error) }));
    return true;
  }
  execute(message.id, message.operation, message.timeoutMs, message.files).then(value => respond({ ok: true, value }), error => respond({ ok: false, error: errorData(error) }));
  return true;
});
