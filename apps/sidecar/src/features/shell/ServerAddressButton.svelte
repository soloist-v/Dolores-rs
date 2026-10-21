<script lang="ts">
  import { Globe, Copy, Check, RefreshCw } from "@lucide/svelte";
  import { isDesktop } from "../../platform/desktop";
  import { getServerInfo, type ServerInfo } from "../../platform/request";
  import {
    openMarkdownLink,
    copyTextToClipboard,
  } from "../../platform/browser";
  let open = $state(false);
  let info = $state<ServerInfo | null>(null);
  let error = $state("");
  let copied = $state("");
  let loading = $state(false);
  let container: HTMLDivElement;
  async function load() {
    loading = true;
    error = "";
    try {
      info = isDesktop
        ? await getServerInfo()
        : {
            localUrl: location.origin,
            addresses: [location.origin],
            port:
              Number(location.port) ||
              (location.protocol === "https:" ? 443 : 80),
          };
    } catch (failure) {
      error = String(failure);
    } finally {
      loading = false;
    }
  }
  async function copy(address: string) {
    copied = (await copyTextToClipboard(address)) ? address : "";
    if (!copied) error = "Copy failed";
  }
</script>

<svelte:window
  onmousedown={(event) => {
    if (open && !container?.contains(event.target as Node)) open = false;
  }}
  onkeydown={(event) => {
    if (event.key === "Escape") open = false;
  }}
/>
<div
  bind:this={container}
  class="relative h-full"
  role="presentation"
  onmousedown={(event) => event.stopPropagation()}
  ondblclick={(event) => event.stopPropagation()}
>
  <button
    type="button"
    class="grid h-full w-9 place-items-center hover:bg-zinc-800 hover:text-white"
    title="Server address"
    aria-label="Server address"
    aria-haspopup="dialog"
    aria-expanded={open}
    onclick={() => {
      open = !open;
      copied = "";
      if (open) void load();
    }}
  >
    <Globe size={14} aria-hidden="true" />
  </button>
  {#if open}
    <div
      class="absolute right-0 top-full z-50 mt-1 w-72 rounded-lg border border-zinc-700 bg-zinc-950 p-3 text-sm shadow-xl"
      role="dialog"
      aria-label="Server address"
      tabindex="-1"
    >
      <div class="mb-2 flex items-center justify-between">
        <span class="font-medium"
          >{error
            ? "Server unavailable"
            : loading
              ? "Connecting…"
              : "Server running"}</span
        >
        <button
          type="button"
          aria-label="Refresh server address"
          title="Refresh"
          class="rounded p-1 hover:bg-zinc-800"
          disabled={loading}
          onclick={() => void load()}
        >
          <RefreshCw size={13} aria-hidden="true" />
        </button>
      </div>
      {#if error}<p class="mb-2 break-words text-red-400" role="alert">
          {error}
        </p>{/if}
      {#each info?.addresses ?? [] as address}
        <div class="flex items-center gap-2 py-1">
          <a
            href={address}
            target="_blank"
            rel="noreferrer"
            class="min-w-0 flex-1 break-all font-mono text-xs hover:underline"
            onclick={(event) => {
              event.preventDefault();
              void openMarkdownLink(address);
            }}>{address}</a
          >
          <button
            type="button"
            class="rounded p-1.5 hover:bg-zinc-800"
            aria-label={copied === address
              ? "Copied address"
              : "Copy server address"}
            title={copied === address ? "Copied" : "Copy"}
            onclick={() => void copy(address)}
          >
            {#if copied === address}<Check
                size={14}
                aria-hidden="true"
              />{:else}<Copy size={14} aria-hidden="true" />{/if}
          </button>
        </div>
      {/each}
      <p class="mt-2 text-xs text-zinc-400">
        Open the LAN address on a phone connected to the same network.
      </p>
    </div>
  {/if}
</div>
