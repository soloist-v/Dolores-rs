import { api } from "../shared/browser.js";
import { failure, type Invocation } from "../shared/protocol.js";
import { EventBuffer } from "../background/logs.js";

export class ChromiumDriver {
  private attached = new Map<number, Promise<void>>();
  private network = new Map<number, EventBuffer>();
  private console = new Map<number, EventBuffer>();
  constructor(private changed: (entity: string, tabId?: string) => void, private key: (chord: string) => any) {
    api.debugger.onDetach.addListener((source: any) => { this.attached.delete(source.tabId); this.network.delete(source.tabId); this.console.delete(source.tabId); this.changed("tabs", String(source.tabId)); });
    api.debugger.onEvent.addListener((source: any, method: string, params: any) => {
      const buffer = method.startsWith("Network.") || method.startsWith("Fetch.") ? this.network.get(source.tabId) : method === "Runtime.consoleAPICalled" || method === "Runtime.exceptionThrown" || method.startsWith("Log.") ? this.console.get(source.tabId) : undefined;
      if (buffer) { buffer.push({ method, params }); this.changed(method.startsWith("Network.") || method.startsWith("Fetch.") ? "network" : "console", String(source.tabId)); }
    });
  }
  async send(tabId: number, method: string, params: any = {}) {
    let attaching = this.attached.get(tabId);
    if (!attaching) {
      attaching = Promise.resolve(api.debugger.attach({ tabId }, "1.3"));
      this.attached.set(tabId, attaching);
      try { await attaching; } catch (error) { this.attached.delete(tabId); throw error; }
    }
    await attaching;
    return await api.debugger.sendCommand({ tabId }, method, params ?? {});
  }
  async release() {
    for (const [tabId, attached] of this.attached) { try { await attached; await api.debugger.detach({ tabId }); } catch {} }
    this.attached.clear(); this.network.clear(); this.console.clear();
  }
  async execute(invocation: Invocation, point: (operation?: any) => Promise<any>, dom: () => Promise<any>) {
    const operation = invocation.operation, tab = Number(invocation.target?.tabId);
    switch (operation.action) {
      case "click": case "hover": {
        const { x, y } = await point();
        await this.send(tab, "Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
        if (operation.action === "click") for (let count = 1; count <= operation.count; count++) {
          const base = { x, y, button: operation.button, clickCount: count };
          await this.send(tab, "Input.dispatchMouseEvent", { ...base, type: "mousePressed" });
          await this.send(tab, "Input.dispatchMouseEvent", { ...base, type: "mouseReleased" });
        }
        return { inputMode: "trusted" };
      }
      case "type": await point(); await domFocus(invocation, dom); await this.send(tab, "Input.insertText", { text: operation.text }); return { inputMode: "trusted" };
      case "press": {
        if (operation.locator) await domFocus(invocation, dom);
        const chord = this.key(operation.key), base = { key: chord.key, code: chord.code, modifiers: chord.modifiers, windowsVirtualKeyCode: chord.windowsVirtualKeyCode };
        const text = chord.key.length === 1 && !(chord.modifiers & 7) ? chord.key : chord.key === "Enter" ? "\r" : undefined;
        await this.send(tab, "Input.dispatchKeyEvent", { ...base, type: text ? "keyDown" : "rawKeyDown", ...(text ? { text, unmodifiedText: text } : {}) });
        await this.send(tab, "Input.dispatchKeyEvent", { ...base, type: "keyUp" });
        return { inputMode: "trusted" };
      }
      case "drag": {
        const start = await point({ action: "hover", locator: operation.source });
        const end = await point({ action: "hover", locator: operation.destination });
        await this.send(tab, "Input.dispatchMouseEvent", { type: "mouseMoved", x: start.x, y: start.y });
        await this.send(tab, "Input.dispatchMouseEvent", { type: "mousePressed", x: start.x, y: start.y, button: "left", clickCount: 1 });
        for (let step = 1; step <= 8; step++) await this.send(tab, "Input.dispatchMouseEvent", { type: "mouseMoved", x: start.x + (end.x - start.x) * step / 8, y: start.y + (end.y - start.y) * step / 8, button: "left", buttons: 1 });
        await this.send(tab, "Input.dispatchMouseEvent", { type: "mouseReleased", x: end.x, y: end.y, button: "left", clickCount: 1 });
        return { inputMode: "trusted" };
      }
      case "evaluate": {
        const result = await this.send(tab, "Runtime.evaluate", { expression: operation.expression, awaitPromise: true, returnByValue: true });
        if (result.exceptionDetails) failure("javascript_error", result.exceptionDetails.text + ": " + (result.exceptionDetails.exception?.description ?? ""));
        return { value: result.result.value ?? null, ...(result.result.unserializableValue ? { unserializableValue: result.result.unserializableValue } : {}) };
      }
      case "screenshot": {
        const params: any = { format: "png", captureBeyondViewport: operation.fullPage };
        if (operation.fullPage) { const layout = await this.send(tab, "Page.getLayoutMetrics"); const size = layout.cssContentSize ?? layout.contentSize; params.clip = { x: 0, y: 0, width: size.width, height: size.height, scale: 1 }; }
        const result = await this.send(tab, "Page.captureScreenshot", params);
        return { data: result.data, mimeType: "image/png" };
      }
      case "pdf": { const result = await this.send(tab, "Page.printToPDF", { landscape: operation.landscape, printBackground: true }); return { data: result.data, mimeType: "application/pdf" }; }
      case "network": case "console": {
        const network = operation.action === "network", buffers = network ? this.network : this.console;
        let buffer = buffers.get(tab);
        if (!buffer) { buffer = new EventBuffer(); buffers.set(tab, buffer); }
        if (operation.mode === "clear") buffer.clear();
        if (operation.mode === "start") for (const method of network ? ["Network.enable"] : ["Runtime.enable", "Log.enable"]) await this.send(tab, method);
        if (operation.mode === "stop") { for (const method of network ? ["Network.disable"] : ["Runtime.disable", "Log.disable"]) await this.send(tab, method); buffers.delete(tab); }
        return buffer.read(operation.limit);
      }
      case "intercept":
        if (operation.patterns.length) { this.network.set(tab, this.network.get(tab) ?? new EventBuffer()); await this.send(tab, "Fetch.enable", { patterns: operation.patterns.map((urlPattern: string) => ({ urlPattern, requestStage: "Request" })) }); }
        else await this.send(tab, "Fetch.disable");
        return { enabled: operation.patterns.length > 0 };
      case "respond": {
        const method = operation.decision === "abort" ? "Fetch.failRequest" : operation.decision === "fulfill" ? "Fetch.fulfillRequest" : "Fetch.continueRequest";
        return await this.send(tab, method, { ...(operation.decision === "abort" ? { errorReason: "Aborted" } : {}), ...operation.response, requestId: operation.requestId });
      }
      case "emulate":
        if (operation.width || operation.height) await this.send(tab, "Emulation.setDeviceMetricsOverride", { width: operation.width ?? 1280, height: operation.height ?? 720, deviceScaleFactor: 1, mobile: false });
        if (operation.userAgent != null) await this.send(tab, "Emulation.setUserAgentOverride", { userAgent: operation.userAgent });
        if (operation.offline != null) { await this.send(tab, "Network.enable"); await this.send(tab, "Network.emulateNetworkConditions", { offline: operation.offline, latency: 0, downloadThroughput: -1, uploadThroughput: -1 }); }
        if (operation.timezone != null) await this.send(tab, "Emulation.setTimezoneOverride", { timezoneId: operation.timezone });
        if (operation.geolocation) await this.send(tab, "Emulation.setGeolocationOverride", operation.geolocation);
        return { updated: true };
      case "dialog": return await this.send(tab, "Page.handleJavaScriptDialog", { accept: operation.accept, promptText: operation.text ?? "" });
      case "cdp": return await this.send(tab, operation.method, operation.params);
      default: failure("unsupported", `Chromium driver cannot execute ${operation.action}`);
    }
  }
}

async function domFocus(invocation: Invocation, dom: () => Promise<any>) {
  const old = invocation.operation;
  try { invocation.operation = { action: "focus", locator: old.locator }; await dom(); }
  finally { invocation.operation = old; }
}
