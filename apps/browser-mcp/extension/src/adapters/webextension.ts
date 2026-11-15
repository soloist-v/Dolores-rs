import { api } from "../shared/browser.js";
import { failure, type Invocation, type BrowserKind } from "../shared/protocol.js";
import { ChromiumDriver } from "./chromium.js";
import { EventBuffer } from "../background/logs.js";

const chromiumOperations = new Set(["click", "hover", "type", "press", "drag", "evaluate", "screenshot", "pdf", "network", "console", "intercept", "respond", "emulate", "dialog", "cdp"]);
const domOperations = new Set(["snapshot", "query", "read", "click", "fill", "type", "press", "check", "select", "hover", "focus", "scroll", "drag", "wait", "storage", "upload"]);

export class WebExtensionDriver {
  readonly chromium?: ChromiumDriver;
  private requests = new Map<number, EventBuffer>();
  private observing = new Set<number>();
  private navigation = new Map<number, number>();
  constructor(readonly browser: BrowserKind, private changed: (entity: string, tab?: string) => void, key: (chord: string) => any) {
    if (browser !== "firefox") this.chromium = new ChromiumDriver(changed, key);
    for (const event of [api.tabs.onCreated, api.tabs.onRemoved, api.tabs.onActivated]) event.addListener(() => changed("tabs"));
    api.tabs.onUpdated.addListener((id: number, update: any) => { if (update.status || update.url) { this.navigation.set(id, (this.navigation.get(id) ?? 0) + 1); changed("document", String(id)); } });
    for (const event of [api.windows.onCreated, api.windows.onRemoved]) event.addListener(() => changed("windows"));
    api.downloads.onChanged.addListener(() => changed("downloads"));
    if (browser === "firefox") for (const event of [api.webRequest.onBeforeRequest, api.webRequest.onCompleted, api.webRequest.onErrorOccurred]) event.addListener((details: any) => {
      if (!this.observing.has(details.tabId)) return;
      let buffer = this.requests.get(details.tabId); if (!buffer) { buffer = new EventBuffer(); this.requests.set(details.tabId, buffer); }
      buffer.push(details); changed("network", String(details.tabId));
    }, { urls: ["<all_urls>"] });
  }
  capabilities(): string[] {
    const common = ["dom", "tabs", "windows", "frames", "screenshot", "cookies", "storage", "downloads", "upload", "network"];
    return this.chromium ? [...common, "debugger", "evaluate", "network_intercept", "console", "emulation", "dialog", "pdf", "trusted_input"] : common;
  }
  async release() { await this.chromium?.release(); this.observing.clear(); this.requests.clear(); }
  private tab(invocation: Invocation) {
    const tab = Number(invocation.target?.tabId);
    if (!Number.isSafeInteger(tab) || tab <= 0) failure("invalid_params", "tabId must identify an existing browser tab");
    return tab;
  }
  private frame(invocation: Invocation) {
    const frame = Number(invocation.target?.frameId ?? "0");
    if (!Number.isSafeInteger(frame) || frame < 0) failure("invalid_params", "frameId must be a browser frame ID");
    return frame;
  }
  private async content(invocation: Invocation, payload: any, signal: AbortSignal) {
    const tab = this.tab(invocation), frame = this.frame(invocation), options = { frameId: frame };
    let available = false;
    try { available = !!(await api.tabs.sendMessage(tab, { channel: "dolores-browser", ping: true }, options))?.ok; } catch {}
    if (!available) {
      try { await api.scripting.executeScript({ target: { tabId: tab, frameIds: [frame] }, files: ["content/loader.js"] }); }
      catch (error) {
        if (/permission|cannot access|denied/i.test(String(error))) failure("permission_denied", "Allow website access in the Dolores Browser MCP extension settings, then retry this operation");
        throw error;
      }
      for (let attempt = 0; attempt < 40 && !available; attempt++) {
        if (signal.aborted) failure("cancelled", "Cancelled before page dispatch");
        try { available = !!(await api.tabs.sendMessage(tab, { channel: "dolores-browser", ping: true }, options))?.ok; } catch {}
        if (!available) await new Promise(resolve => setTimeout(resolve, 50));
      }
    }
    if (!available) failure("unsupported_page", "Content scripts cannot run on this page or frame");
    if (signal.aborted) failure("cancelled", "Cancelled before page dispatch");
    const cancel = () => { void api.tabs.sendMessage(tab, { channel: "dolores-browser", id: invocation.id, cancel: true }, options).catch(() => {}); };
    signal.addEventListener("abort", cancel, { once: true });
    try {
      const response = await api.tabs.sendMessage(tab, { channel: "dolores-browser", id: invocation.id, timeoutMs: invocation.timeoutMs, operation: invocation.operation, files: invocation.files, ...payload }, options);
      if (!response?.ok) failure(response?.error?.code ?? "browser_error", response?.error?.message ?? "Content port returned no result");
      return response.value;
    } finally { signal.removeEventListener("abort", cancel); }
  }
  async execute(invocation: Invocation, signal: AbortSignal): Promise<any> {
    const op = invocation.operation;
    switch (op.action) {
      case "tabs": return { tabs: (await api.tabs.query({})).map((tab: any) => ({ tabId: String(tab.id), windowId: tab.windowId, title: tab.title, url: tab.url, active: tab.active, status: tab.status })) };
      case "new_tab": { const tab = await api.tabs.create({ url: op.url, active: op.active }); const settled = await this.waitNavigation({ ...invocation, target: { tabId: String(tab.id) } }, signal, op.url); return { ...settled, windowId: tab.windowId }; }
      case "close_tab": await api.tabs.remove(this.tab(invocation)); return { closed: true };
      case "activate_tab": { const tab = await api.tabs.update(this.tab(invocation), { active: true }); await api.windows.update(tab.windowId, { focused: true }); return { activated: true }; }
      case "navigate": await api.tabs.update(this.tab(invocation), { url: op.url }); return await this.waitNavigation(invocation, signal);
      case "reload": await api.tabs.reload(this.tab(invocation)); return await this.waitNavigation(invocation, signal);
      case "back": await api.tabs.goBack(this.tab(invocation)); return await this.waitNavigation(invocation, signal);
      case "forward": await api.tabs.goForward(this.tab(invocation)); return await this.waitNavigation(invocation, signal);
      case "frames": return { frames: (await api.webNavigation.getAllFrames({ tabId: this.tab(invocation) })).map((frame: any) => ({ ...frame, frameId: String(frame.frameId), parentFrameId: String(frame.parentFrameId) })) };
      case "cookies":
        if (op.mode === "get") return { cookies: await api.cookies.getAll(op.url ? { url: op.url } : {}) };
        if (!op.cookie || typeof op.cookie !== "object") failure("invalid_params", "cookie is required");
        return { cookie: op.mode === "set" ? await api.cookies.set(op.cookie) : await api.cookies.remove(op.cookie) };
      case "downloads":
        if (op.cancel) { if (op.id == null) failure("invalid_params", "Download id is required"); await api.downloads.cancel(op.id); return { cancelled: true }; }
        return { downloads: await api.downloads.search({ ...(op.id != null ? { id: op.id } : {}), limit: 100, orderBy: ["-startTime"] }) };
      case "windows":
        switch (op.mode) {
          case "list": return { windows: await api.windows.getAll({ populate: true }) };
          case "create": return { window: await api.windows.create(op.properties ?? {}) };
          case "update": if (op.windowId == null) failure("invalid_params", "windowId is required"); return { window: await api.windows.update(op.windowId, op.properties ?? {}) };
          case "remove": if (op.windowId == null) failure("invalid_params", "windowId is required"); await api.windows.remove(op.windowId); return { removed: true };
        }
        break;
    }
    const tab = this.tab(invocation), frame = this.frame(invocation);
    if (this.chromium && chromiumOperations.has(op.action)) {
      // Debugger input coordinates refer to the root viewport. Iframes use the
      // DOM port until the caller selects a driver with native frame addressing.
      if (frame !== 0 && ["click", "hover", "type", "press", "drag"].includes(op.action)) return await this.content(invocation, {}, signal);
      if (frame !== 0 && ["evaluate", "screenshot", "pdf"].includes(op.action)) failure("unsupported", "This debugger operation targets the root tab; use browser_cdp with an explicit frame execution context");
      return await this.chromium.execute(invocation, operation => this.content({ ...invocation, operation: operation ?? op }, { prepare: true }, signal), () => this.content(invocation, {}, signal));
    }
    if (op.action === "network") {
      let buffer = this.requests.get(tab); if (!buffer) { buffer = new EventBuffer(); this.requests.set(tab, buffer); }
      if (op.mode === "start") this.observing.add(tab);
      if (op.mode === "stop") this.observing.delete(tab);
      if (op.mode === "clear") buffer.clear();
      return { ...buffer.read(op.limit), source: "web_request_metadata" };
    }
    if (op.action === "screenshot") {
      if (op.fullPage) failure("unsupported", "Full-page Firefox screenshots require a BiDi connection");
      const info = await api.tabs.get(tab);
      if (!info.active) failure("unsupported", "Extension screenshots require the target tab to be active; use browser_activate_tab or connect BiDi");
      const url = await api.tabs.captureVisibleTab(info.windowId, { format: "png" });
      return { mimeType: "image/png", data: url.slice(url.indexOf(",") + 1) };
    }
    if (domOperations.has(op.action)) return await this.content(invocation, {}, signal);
    failure("unsupported", `${op.action} requires a debugger or Firefox BiDi connection`);
  }
  private async waitNavigation(invocation: Invocation, signal: AbortSignal, openingUrl?: string) {
    const id = this.tab(invocation), deadline = Date.now() + invocation.timeoutMs;
    do {
      if (signal.aborted) failure("outcome_unknown", "Navigation was dispatched before cancellation");
      const tab = await api.tabs.get(id);
      // Firefox can return the new tab's initial completed about:blank before
      // the requested navigation starts. Do not dispatch into that document.
      if (tab.status === "complete" && (!openingUrl || openingUrl === "about:blank" || (tab.url && tab.url !== "about:blank"))) return { tabId: String(id), url: tab.url, title: tab.title };
      await new Promise(resolve => setTimeout(resolve, 50));
    } while (Date.now() < deadline);
    failure("outcome_unknown", "Navigation was dispatched but did not settle before its deadline");
  }
}
