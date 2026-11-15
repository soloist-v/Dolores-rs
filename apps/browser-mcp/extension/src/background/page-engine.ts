import type { Engine } from "../wasm/dolores_browser_wasm.js";
import { failure, unpack } from "../shared/protocol.js";

// WASM runs only in the extension background, never in a website's document.
// Each frame/document gets a separate registry; a fresh epoch prevents old
// references from aliasing after eviction or a service-worker restart.
export class PageEngines {
  private entries = new Map<string, { tabId: number; documentId: string; epoch: string; engine: Engine }>();
  constructor(private create: () => Engine) {}

  releaseTab(tabId: number) {
    for (const [key, entry] of this.entries) if (entry.tabId === tabId) {
      entry.engine.free(); this.entries.delete(key);
    }
  }

  invoke(message: any, sender: any): any {
    if (!Number.isInteger(sender.tab?.id) || !Number.isInteger(sender.frameId)) failure("invalid_params", "A page engine requires an explicit tab and frame");
    if (typeof message.documentId !== "string" || !/^[a-f0-9]{16,128}$/.test(message.documentId)) failure("invalid_params", "Invalid page document identity");
    const signatures: Record<string, string[]> = { validate: ["string"], prepare: ["string"], observe: ["string", "string"], actionability: ["string"], key: ["string"] };
    const signature = Object.hasOwn(signatures, message.method) ? signatures[message.method] : undefined;
    if (!signature || !Array.isArray(message.args) || message.args.length !== signature.length || message.args.some((arg: any, index: number) => typeof arg !== signature[index] || typeof arg === "string" && arg.length > 8 * 1024 * 1024)) failure("invalid_params", "Invalid page engine request");
    const key = `${sender.tab.id}:${sender.frameId}`;
    let entry = this.entries.get(key);
    if (entry && entry.documentId !== message.documentId) { entry.engine.free(); this.entries.delete(key); entry = undefined; }
    if (!entry) {
      if (this.entries.size >= 128) {
        const oldest = this.entries.keys().next().value!;
        this.entries.get(oldest)!.engine.free(); this.entries.delete(oldest);
      }
      entry = { tabId: sender.tab.id, documentId: message.documentId, epoch: `${message.documentId}:${crypto.randomUUID()}`, engine: this.create() };
    }
    this.entries.delete(key); this.entries.set(key, entry);
    const args = message.args, engine = entry.engine;
    switch (message.method) {
      case "validate": return unpack(engine.validate(args[0]));
      case "prepare": return unpack(engine.prepare(entry.epoch, args[0]));
      case "observe": {
        const document = JSON.parse(args[0]);
        if (document.documentId !== message.documentId) failure("stale_ref", "Page changed during snapshot; take a fresh snapshot");
        document.documentId = entry.epoch;
        return unpack(engine.observe(JSON.stringify(document), args[1]));
      }
      case "actionability": return unpack(engine.actionability(args[0]));
      case "key": return unpack(engine.key(args[0]));
      default: failure("invalid_params", "Unknown page engine operation");
    }
  }
}
