<script lang="ts">
  import { appWindow } from "../../platform/windows";
  import appIcon from "../../assets/icon.png";
  import { desktopApi } from "../../platform/operations";

  let {
    hasRunningSession,
    restore,
  }: {
    hasRunningSession: boolean;
    restore: () => void;
  } = $props();

  $effect(() => {
    void desktopApi.syncBubbleState(hasRunningSession).catch(console.error);
  });

  let dragStartRef: { current: { x: number; y: number } | null } = {
    current: null,
  };
</script>

<div
  role="presentation"
  class="grid h-screen w-screen place-items-center overflow-hidden bg-transparent"
  data-bubble="true"
  oncontextmenu={(event) => {
    event.preventDefault();
    event.stopPropagation();
    void desktopApi.popupBubbleMenu({
      x: event.clientX,
      y: event.clientY,
    });
  }}
  onmousedown={(event) => {
    if (event.button === 0 && event.detail === 1) {
      dragStartRef.current = { x: event.screenX, y: event.screenY };
      void appWindow.startDragging();
    }
  }}
  ondblclick={(event) => {
    event.stopPropagation();
    restore();
  }}
>
  <button
    type="button"
    class="relative grid size-[68px] place-items-center rounded-full border border-zinc-700 bg-zinc-950/95 p-0 hover:border-sky-500/60 hover:bg-zinc-900/95"
    title="Restore Dolores"
    aria-label="Restore Dolores"
    ondblclick={(event) => event.stopPropagation()}
    onclick={(event) => {
      event.stopPropagation();
      const dragStart = dragStartRef.current;
      dragStartRef.current = null;
      if (
        dragStart &&
        Math.hypot(event.screenX - dragStart.x, event.screenY - dragStart.y) > 4
      ) {
        return;
      }
      restore();
    }}
  >
    <img class="size-8 rounded-lg" src={appIcon} alt="" draggable={false} />

    <span
      class={hasRunningSession
        ? "absolute bottom-2 right-2 size-3 rounded-full border border-zinc-950 bg-emerald-400"
        : "absolute bottom-2 right-2 size-3 rounded-full border border-zinc-950 bg-zinc-500"}
    ></span>
  </button>
</div>
