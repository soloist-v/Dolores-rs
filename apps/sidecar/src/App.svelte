<script lang="ts">
  import { RefreshCw } from "@lucide/svelte";
  import SidecarApp from "./features/shell/SidecarApp.svelte";
  import { desktopWindow } from "./platform/desktop";
  import { reportFrontendError } from "./app/frontendDiagnostics";
  import { readStoredAppTheme } from "./app/theme";
  const label = desktopWindow.label;
  const theme = readStoredAppTheme(localStorage);
</script>

<svelte:boundary
  onerror={(error) => reportFrontendError("svelte-render", error, label)}
>
  {#if label === "session-drag-preview"}
    <div
      class="session-drag-preview"
      data-session-drag-preview="true"
      data-preview-tone={theme === "dark" || theme === "glass"
        ? "dark"
        : "light"}
      aria-hidden="true"
    >
      <div class="session-drag-preview-surface"></div>
    </div>
  {:else}<SidecarApp />{/if}
  {#snippet failed(error)}
    <main
      class="frontend-crash-screen"
      data-dolores-app-ready="true"
      role="alert"
    >
      <section class="frontend-crash-content">
        <h1>Dolores couldn't render this window</h1>
        <p>
          Reload the window to continue. Your sessions and running agents are
          unaffected.
        </p>
        <pre>{error instanceof Error ? error.message : String(error)}</pre>
        <button type="button" onclick={() => location.reload()}
          ><RefreshCw size={15} />Reload window</button
        >
      </section>
    </main>
  {/snippet}
</svelte:boundary>
