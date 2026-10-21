<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import { normalizeStatus } from "./utils";
  import { normalizeAgentLiveStatus } from "./utils";
  import { hasPassedSessionDetachThreshold } from "../../app/sessionDetachDrag";
  import { isScreenPointOutsideBounds } from "../../app/sessionDetachDrag";
  import { MessageSquare } from "@lucide/svelte";
  import { sessionHint } from "./utils";
  import SessionStatusIcon from "./SessionStatusIcon.svelte";
  import { MessageSquarePlus } from "@lucide/svelte";
  import type { MouseEventFor } from "../../lib/dom";
  import type { PointerEventFor } from "../../lib/dom";

  let {
    addToContext,
    nested = false,
    onContextMenu,
    session,
    openSession,
    openSessionInNewWindow,
    dragSessionInNewWindow,
  }: {
    addToContext?: () => void;
    nested?: boolean;
    onContextMenu: (event: MouseEventFor, session: SessionSummary) => void;
    session: SessionSummary;
    openSession: (session: SessionSummary) => void;
    openSessionInNewWindow: (session: SessionSummary) => void;
    dragSessionInNewWindow: (session: SessionSummary) => Promise<boolean>;
  } = $props();

  let status = $derived(normalizeStatus(session.status));

  let agentLiveStatus = $derived(
    normalizeAgentLiveStatus(session.agentLiveStatus),
  );

  let pointerDragRef: {
    current: {
      pointerId: number;
      originX: number;
      originY: number;
      active: boolean;
    } | null;
  } = { current: null };

  let nativeDragRef: { current: Promise<boolean> | null } = { current: null };

  let suppressClickRef = { current: false };

  let dragging = $state(false);
  const setDragging = (update: StateUpdate<typeof dragging>) => {
    dragging = applyStateUpdate(dragging, update);
  };

  function clearPointerDrag() {
    pointerDragRef.current = null;
    setDragging(false);
  }

  function handlePointerDown(event: PointerEventFor<HTMLButtonElement>) {
    if (event.button !== 0 || event.pointerType !== "mouse") {
      return;
    }
    pointerDragRef.current = {
      pointerId: event.pointerId,
      originX: event.screenX,
      originY: event.screenY,
      active: false,
    };
    suppressClickRef.current = false;
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function handlePointerMove(event: PointerEventFor<HTMLButtonElement>) {
    const drag = pointerDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) {
      return;
    }
    if (
      !drag.active &&
      !hasPassedSessionDetachThreshold(
        { x: drag.originX, y: drag.originY },
        { x: event.screenX, y: event.screenY },
      )
    ) {
      return;
    }
    drag.active = true;
    suppressClickRef.current = true;
    event.preventDefault();
    setDragging(true);
    if (!nativeDragRef.current) {
      const nativeDrag = dragSessionInNewWindow(session);
      nativeDragRef.current = nativeDrag;
      void nativeDrag.then(() => {
        if (nativeDragRef.current !== nativeDrag) {
          return;
        }
        nativeDragRef.current = null;
        clearPointerDrag();
        window.setTimeout(() => {
          suppressClickRef.current = false;
        }, 0);
      });
    }
  }

  function handlePointerUp(event: PointerEventFor<HTMLButtonElement>) {
    const drag = pointerDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) {
      return;
    }
    const nativeDrag = nativeDragRef.current;
    const shouldDetach =
      drag.active &&
      isScreenPointOutsideBounds(
        { x: event.screenX, y: event.screenY },
        {
          left: window.screenX,
          top: window.screenY,
          width: window.outerWidth,
          height: window.outerHeight,
        },
      );
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    clearPointerDrag();
    if (!drag.active) {
      return;
    }
    event.preventDefault();
    window.setTimeout(() => {
      suppressClickRef.current = false;
    }, 0);
    if (!nativeDrag && shouldDetach) {
      openSessionInNewWindow(session);
    }
  }

  function handlePointerCancel(event: PointerEventFor<HTMLButtonElement>) {
    if (pointerDragRef.current?.pointerId !== event.pointerId) {
      return;
    }
    const wasActive = pointerDragRef.current.active;
    clearPointerDrag();
    if (wasActive && !nativeDragRef.current) {
      window.setTimeout(() => {
        suppressClickRef.current = false;
      }, 0);
    }
  }
</script>

<div
  class={dragging
    ? "group flex w-full items-center rounded bg-sky-500/10 opacity-70"
    : "group flex w-full items-center rounded hover:bg-zinc-900"}
>
  <button
    type="button"
    aria-grabbed={dragging}
    class={`min-w-0 flex-1 ${dragging ? "cursor-grabbing" : "cursor-grab"} ${nested ? "pl-3" : "pl-2"} py-1.5 text-left`}
    onclick={(event) => {
      if (suppressClickRef.current) {
        event.preventDefault();
        suppressClickRef.current = false;
        return;
      }
      openSession(session);
    }}
    oncontextmenu={(event) => onContextMenu(event, session)}
    onlostpointercapture={handlePointerCancel}
    onpointercancel={handlePointerCancel}
    onpointerdown={handlePointerDown}
    onpointermove={handlePointerMove}
    onpointerup={handlePointerUp}
  >
    <div class="flex min-h-6 items-center gap-2">
      {#if !nested}<MessageSquare
          size={13}
          class="shrink-0 text-zinc-600"
          aria-hidden="true"
        ></MessageSquare>{/if}

      <div
        class="min-w-0 flex-1 truncate text-xs text-zinc-300"
        title={sessionHint(session)}
      >
        {session.title}
      </div>

      <SessionStatusIcon {agentLiveStatus} {status}></SessionStatusIcon>
    </div>
  </button>

  {#if addToContext}<button
      type="button"
      class="mr-1 grid size-7 shrink-0 place-items-center rounded text-zinc-500 opacity-0 transition-opacity hover:bg-zinc-800 hover:text-zinc-200 group-hover:opacity-100 focus:opacity-100"
      title="Add session to context"
      aria-label={`Add ${session.title || "session"} to context`}
      onclick={addToContext}
    >
      <MessageSquarePlus size={14} aria-hidden="true"></MessageSquarePlus>
    </button>{/if}
</div>
