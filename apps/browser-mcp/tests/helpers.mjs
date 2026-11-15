import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

export async function waitFor(predicate, timeout = 15000) {
  const until = Date.now() + timeout;
  let last;
  do { try { const value = await predicate(); if (value) return value; } catch (error) { last = error; } await delay(100); } while (Date.now() < until);
  throw new Error("Timed out waiting for state" + (last ? ": " + last.message : ""));
}

export class McpClient {
  constructor(binary, directory) {
    const config = typeof binary === "object" ? binary : { command: binary, args: ["serve", "--data-dir", directory, "--profiles", "all"] };
    this.process = spawn(config.command, config.args, { stdio: ["pipe", "pipe", "pipe"] });
    this.pending = new Map(); this.next = 0; this.stderr = "";
    this.process.stderr.on("data", data => { this.stderr += data; });
    createInterface({ input: this.process.stdout }).on("line", line => {
      try { const value = JSON.parse(line); if (value.id != null) { const pending = this.pending.get(value.id); if (pending) { this.pending.delete(value.id); clearTimeout(pending.timeout); value.error ? pending.reject(new Error(JSON.stringify(value.error))) : pending.resolve(value.result); } } }
      catch (error) { for (const pending of this.pending.values()) pending.reject(error); }
    });
    this.process.on("exit", () => { for (const pending of this.pending.values()) { clearTimeout(pending.timeout); pending.reject(new Error("MCP process exited: " + this.stderr)); } this.pending.clear(); });
  }
  rpc(method, params) {
    const id = ++this.next;
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => { this.pending.delete(id); reject(new Error(`MCP ${method} timed out: ${this.stderr}`)); }, 45000);
      this.pending.set(id, { resolve, reject, timeout });
      this.process.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  }
  async start() {
    await this.rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "dolores-browser-tests", version: "1" } });
    this.process.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
    return this;
  }
  async raw(name, args = {}) { return await this.rpc("tools/call", { name, arguments: args }); }
  async call(name, args = {}) {
    const result = await this.raw(name, args);
    if (result.isError) throw Object.assign(new Error(JSON.stringify(result.structuredContent ?? result.content)), result.structuredContent?.error);
    return result.structuredContent ?? JSON.parse(result.content[0].text);
  }
  async stop() {
    this.process.stdin.end();
    await Promise.race([new Promise(resolve => this.process.once("exit", resolve)), delay(3000)]);
    if (this.process.exitCode === null) this.process.kill();
  }
}
