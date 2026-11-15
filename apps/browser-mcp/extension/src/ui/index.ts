import { api } from "../shared/browser.js";
const config = document.getElementById("mcp-config") as HTMLTextAreaElement;
const copy = document.getElementById("copy-config") as HTMLButtonElement;
async function refresh() {
  try {
    const state = await api.runtime.sendMessage({ type: "status" });
    document.getElementById("status")!.textContent = `${state.browser}: ${state.status}`;
    document.getElementById("error")!.textContent = state.lastError ?? "";
    document.getElementById("connection")!.textContent = state.connectionId ?? "";
    document.getElementById("capabilities")!.textContent = state.capabilities.join(", ");
    const text = state.mcpConfig ? JSON.stringify(state.mcpConfig, null, 2) : "";
    if (config.value !== text) {
      config.value = text;
      document.getElementById("copy-result")!.textContent = "";
    }
    copy.disabled = !text;
    document.getElementById("setup-hint")!.hidden = Boolean(text);
    const granted = await api.permissions.contains({ origins: ["<all_urls>"] });
    document.getElementById("site-access")!.textContent = granted ? "Website access enabled" : "Website access is limited. Allow access to control pages.";
    (document.getElementById("grant-access") as HTMLButtonElement).hidden = granted;
  } catch (error) { document.getElementById("error")!.textContent = String(error); }
}
copy.addEventListener("click", async () => {
  try {
    await navigator.clipboard.writeText(config.value);
    document.getElementById("copy-result")!.textContent = "Copied";
  } catch {
    config.focus(); config.select();
    document.getElementById("copy-result")!.textContent = "Select and copy the configuration manually.";
  }
});
document.getElementById("reconnect")!.addEventListener("click", async () => { await api.runtime.sendMessage({ type: "reconnect" }); await refresh(); });
document.getElementById("grant-access")!.addEventListener("click", async () => {
  try { await api.permissions.request({ origins: ["<all_urls>"] }); await refresh(); }
  catch (error) { document.getElementById("error")!.textContent = String(error); }
});
await refresh();
setInterval(() => { void refresh(); }, 1000);
