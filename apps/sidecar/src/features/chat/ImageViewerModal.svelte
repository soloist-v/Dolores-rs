<script lang="ts">
  import { dialogFocus } from "../../lib/dom";
  import { X, Plus, Minus } from "@lucide/svelte";
  import { portal } from "../../lib/dom";
  let {
    src,
    label,
    onClose,
  }: { src: string; label: string; onClose: () => void } = $props();
  let zoom = $state(1);
  let offset = $state({ x: 0, y: 0 });
  type Point = { x: number; y: number };
  const pointers = new Map<number, Point>();
  let drag: Point | undefined;
  let pinch:
    | { distance: number; zoom: number; midpoint: Point; offset: Point }
    | undefined;
  function midpoint(a: Point, b: Point): Point {
    return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
  }
  function beginGesture() {
    const points = [...pointers.values()];
    if (points.length >= 2) {
      const [a, b] = points;
      pinch = {
        distance: Math.max(1, Math.hypot(a.x - b.x, a.y - b.y)),
        zoom,
        midpoint: midpoint(a, b),
        offset: { ...offset },
      };
      drag = undefined;
    } else {
      pinch = undefined;
      drag = points[0]
        ? { x: points[0].x - offset.x, y: points[0].y - offset.y }
        : undefined;
    }
  }
  function endPointer(event: PointerEvent) {
    pointers.delete(event.pointerId);
    beginGesture();
  }
  function scale(delta: number) {
    zoom = Math.max(1, Math.min(8, zoom + delta));
    if (zoom === 1) offset = { x: 0, y: 0 };
  }
</script>

<svelte:window
  onkeydown={(event) => {
    if (event.key === "Escape") onClose();
  }}
/>
<div
  use:portal
  class="image-viewer-overlay"
  role="dialog"
  use:dialogFocus
  tabindex="-1"
  aria-modal="true"
  onkeydown={(event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      onClose();
    }
  }}
  aria-label={label}
  onclick={(event) => {
    if (event.target === event.currentTarget) onClose();
  }}
  onwheel={(event) => {
    event.preventDefault();
    scale(event.deltaY < 0 ? 0.25 : -0.25);
  }}
>
  <div class="image-viewer-toolbar">
    <button title="Zoom out" onclick={() => scale(-0.5)}
      ><Minus size={20} /></button
    ><button title="Zoom in" onclick={() => scale(0.5)}
      ><Plus size={20} /></button
    ><button title="Close image" onclick={onClose}><X size={20} /></button>
  </div>
  <img
    {src}
    alt={label}
    draggable="false"
    style={`transform:translate(${offset.x}px,${offset.y}px) scale(${zoom});touch-action:none`}
    onpointerdown={(event) => {
      if (event.button !== 0) return;
      pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
      event.currentTarget.setPointerCapture(event.pointerId);
      beginGesture();
    }}
    onpointermove={(event) => {
      if (!pointers.has(event.pointerId)) return;
      pointers.set(event.pointerId, { x: event.clientX, y: event.clientY });
      if (pinch && pointers.size >= 2) {
        const [a, b] = [...pointers.values()],
          center = midpoint(a, b);
        zoom = Math.max(
          1,
          Math.min(
            8,
            (pinch.zoom * Math.hypot(a.x - b.x, a.y - b.y)) / pinch.distance,
          ),
        );
        offset =
          zoom === 1
            ? { x: 0, y: 0 }
            : {
                x: pinch.offset.x + center.x - pinch.midpoint.x,
                y: pinch.offset.y + center.y - pinch.midpoint.y,
              };
      } else if (drag && zoom > 1) {
        offset = { x: event.clientX - drag.x, y: event.clientY - drag.y };
      }
    }}
    onpointerup={endPointer}
    onpointercancel={endPointer}
  />
</div>
