<script lang="ts">
  import { onDestroy, type Snippet } from "svelte";
  import { Check, CircleAlert, Copy } from "@lucide/svelte";
  import { copyTextToClipboard } from "../../platform/browser";
  let { children }: { children?: Snippet } = $props();
  let pre = $state<HTMLPreElement>();
  let language = $state("");
  let copyStatus = $state<"idle" | "copied" | "failed">("idle");
  let timer: ReturnType<typeof setTimeout> | undefined;
  let feedback = $derived(
    copyStatus === "copied"
      ? "Code copied"
      : copyStatus === "failed"
        ? "Copy failed"
        : "Copy code",
  );
  $effect(() => {
    if (!pre) return;
    const update = () => {
      language =
        Array.from(pre?.querySelector("code")?.classList ?? [])
          .find((name) => name.startsWith("language-"))
          ?.slice(9) ?? "";
    };
    update();
    const observer = new MutationObserver(update);
    observer.observe(pre, { childList: true, subtree: true, attributes: true });
    return () => observer.disconnect();
  });
  onDestroy(() => clearTimeout(timer));
  async function copyCode(event: MouseEvent) {
    event.preventDefault();
    event.stopPropagation();
    copyStatus = (await copyTextToClipboard(
      pre?.textContent?.replace(/\n$/, "") ?? "",
    ))
      ? "copied"
      : "failed";
    clearTimeout(timer);
    timer = setTimeout(() => {
      copyStatus = "idle";
    }, 1800);
  }
</script>

<div class="markdown-code-block">
  {#if language}<span class="markdown-code-language">{language}</span>{/if}
  <button
    type="button"
    class={`markdown-code-copy markdown-code-copy-${copyStatus}`}
    title={feedback}
    aria-label={feedback}
    onclick={copyCode}
  >
    {#if copyStatus === "copied"}<Check
        size={13}
      />{:else if copyStatus === "failed"}<CircleAlert size={13} />{:else}<Copy
        size={13}
      />{/if}
    <span class="sr-only" aria-live="polite">{feedback}</span>
  </button>
  <pre bind:this={pre}>{@render children?.()}</pre>
</div>
