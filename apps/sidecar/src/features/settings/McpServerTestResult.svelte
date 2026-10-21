<script lang="ts">
  import type { McpServerTestState } from "../../api/contracts/settings";
  import { LoaderCircle } from "@lucide/svelte";

  let { state }: { state: McpServerTestState | null } = $props();

  let testing = $derived(state?.status === "testing");
</script>

{#if !state}{:else}<section aria-live="polite">
    {#if testing}<div
        class="rounded border border-sky-500/35 bg-sky-500/10 px-3 py-3 text-sky-200"
      >
        <div class="flex items-center gap-2">
          <LoaderCircle size={14} class="animate-spin" aria-hidden="true"
          ></LoaderCircle>

          <span>Connecting and discovering tools...</span>
        </div>
      </div>{:else}{#if state.status === "success"}<div
          class="rounded border border-emerald-500/35 bg-emerald-500/10 px-3 py-3 text-emerald-200"
        >
          <div class="font-medium">Connection successful</div>

          <div class="mt-1 text-[11px] text-emerald-300/80">
            Discovered
            {state.toolNames.length}

            {#if state.toolNames.length === 1}{"tool"}{:else}{"tools"}{/if}
            .
          </div>

          {#if state.toolNames.length > 0}<ul
              class="mt-3 max-h-48 space-y-1 overflow-y-auto rounded border border-emerald-500/20 bg-emerald-950/20 px-3 py-2 font-mono text-[11px] leading-5"
            >
              {#each state.toolNames as name, index (`${name}:${index}`)}<li
                  class="break-all"
                >
                  {name}
                </li>{/each}
            </ul>{/if}
        </div>{:else}<div
          class="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-3 text-rose-200"
        >
          <div class="font-medium">Connection failed</div>

          <div
            class="mt-2 whitespace-pre-wrap break-words text-[11px] leading-5 text-rose-200/85"
          >
            {state.error || "Unknown MCP server error"}
          </div>
        </div>{/if}{/if}
  </section>{/if}
