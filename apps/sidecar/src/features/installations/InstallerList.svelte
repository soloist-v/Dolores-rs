<script lang="ts">
  import { PackageOpen } from "@lucide/svelte";
  import type { InstallerPackage } from "../../api/contracts/installations";
  let {
    packages,
    platform,
    icons,
    busy,
    onInstall,
    onRemove,
  }: {
    packages: InstallerPackage[];
    platform: string;
    icons: Record<string, string>;
    busy: boolean;
    onInstall: (installer: InstallerPackage) => void;
    onRemove: (installer: InstallerPackage) => void;
  } = $props();
</script>

<div class="space-y-2 text-xs">
  {#each packages as installer (installer.digest)}
    {@const supported = installer.manifest.platforms.includes(platform)}
    <div class="flex gap-3 rounded-lg border border-zinc-800 p-3">
      {#if icons[installer.digest]}<img
          src={icons[installer.digest]}
          alt=""
          class="size-8 shrink-0 rounded"
        />{:else}<PackageOpen size={24} class="shrink-0 text-zinc-500" />{/if}
      <div class="min-w-0 flex-1 space-y-1">
        <div class="break-words font-medium text-zinc-200">
          {installer.manifest.name}
          <span class="font-normal text-zinc-500"
            >{installer.manifest.version}{installer.builtin
              ? " · Built in"
              : ""}</span
          >
        </div>
        <p class="text-zinc-500">{installer.manifest.description}</p>
        {#if !supported}<p class="text-amber-500">
            Unavailable on {platform}
          </p>{/if}
        <div class="flex gap-3 pt-1">
          <button
            type="button"
            disabled={busy || !supported}
            class="text-sky-400 disabled:opacity-40"
            onclick={() => onInstall(installer)}>Install</button
          >
          {#if !installer.builtin}<button
              type="button"
              disabled={busy}
              class="text-zinc-400"
              onclick={() => onRemove(installer)}>Remove installer</button
            >{/if}
        </div>
      </div>
    </div>
  {/each}
</div>
