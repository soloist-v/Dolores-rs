import type { ResizeDirection } from "./contracts";
import type { WindowBounds } from "./contracts";
import type { WindowPoint } from "./contracts";
import { clamp } from "../lib/format";
import { Window } from "@tauri-apps/api/window";
import { LogicalSize } from "@tauri-apps/api/window";
import { monitorFromPoint } from "@tauri-apps/api/window";
import { desktopWindow } from "./desktop";

export const appWindow = desktopWindow;

export const isBubbleWindow = appWindow.label === "bubble";

export const SESSION_WINDOW_PREFIX = "session-";

export const sessionWindowId = appWindow.label.startsWith(SESSION_WINDOW_PREFIX)
  ? appWindow.label.slice(SESSION_WINDOW_PREFIX.length)
  : null;

export const isSessionWindow = sessionWindowId != null;

export const BUBBLE_SIZE = 72;

export const WINDOW_EDGE_MARGIN = 8;

export const DEFAULT_MAIN_WINDOW_BOUNDS = { width: 480, height: 900 };

export const WINDOW_RESIZE_HANDLES: Array<{
  direction: ResizeDirection;
  className: string;
}> = [
  {
    direction: "North",
    className: "left-2 right-2 top-0 h-1.5 cursor-n-resize",
  },
  {
    direction: "South",
    className: "bottom-0 left-2 right-2 h-1.5 cursor-s-resize",
  },
  {
    direction: "West",
    className: "bottom-2 left-0 top-2 w-1.5 cursor-w-resize",
  },
  {
    direction: "East",
    className: "bottom-2 right-0 top-2 w-1.5 cursor-e-resize",
  },
  { direction: "NorthWest", className: "left-0 top-0 size-2 cursor-nw-resize" },
  {
    direction: "NorthEast",
    className: "right-0 top-0 size-2 cursor-ne-resize",
  },
  {
    direction: "SouthWest",
    className: "bottom-0 left-0 size-2 cursor-sw-resize",
  },
  {
    direction: "SouthEast",
    className: "bottom-0 right-0 size-2 cursor-se-resize",
  },
];

export async function prepareBubbleWindow(window: Window) {
  await window.setShadow(false);
  await window.setSize(new LogicalSize(BUBBLE_SIZE, BUBBLE_SIZE));
}

export async function constrainWindowPosition(
  position: WindowPoint,
  size: { width: number; height: number },
  anchor: WindowPoint,
): Promise<WindowPoint> {
  const monitor = await monitorFromPoint(anchor.x, anchor.y);
  if (!monitor) {
    return {
      x: Math.round(position.x),
      y: Math.round(position.y),
    };
  }

  const left = monitor.workArea.position.x + WINDOW_EDGE_MARGIN;
  const top = monitor.workArea.position.y + WINDOW_EDGE_MARGIN;
  const right =
    monitor.workArea.position.x +
    monitor.workArea.size.width -
    size.width -
    WINDOW_EDGE_MARGIN;
  const bottom =
    monitor.workArea.position.y +
    monitor.workArea.size.height -
    size.height -
    WINDOW_EDGE_MARGIN;

  return {
    x: Math.round(clamp(position.x, left, Math.max(left, right))),
    y: Math.round(clamp(position.y, top, Math.max(top, bottom))),
  };
}

export async function fallbackBubblePosition(
  anchor?: WindowPoint,
): Promise<WindowPoint> {
  const [position, size, scaleFactor] = await Promise.all([
    appWindow.outerPosition(),
    appWindow.outerSize(),
    appWindow.scaleFactor(),
  ]);
  const anchorX = anchor == null ? null : anchor.x * scaleFactor;
  const anchorY = anchor == null ? null : anchor.y * scaleFactor;
  const rawPosition = {
    x:
      anchorX == null
        ? position.x + size.width - BUBBLE_SIZE - 12
        : position.x + anchorX - BUBBLE_SIZE / 2,
    y:
      anchorY == null
        ? position.y + 48
        : position.y + anchorY - BUBBLE_SIZE / 2,
  };
  return constrainWindowPosition(
    rawPosition,
    { width: BUBBLE_SIZE, height: BUBBLE_SIZE },
    {
      x: rawPosition.x + BUBBLE_SIZE / 2,
      y: rawPosition.y + BUBBLE_SIZE / 2,
    },
  );
}

export async function captureWindowBounds(
  window: Window,
): Promise<WindowBounds> {
  const [position, size] = await Promise.all([
    window.outerPosition(),
    window.innerSize(),
  ]);
  return {
    x: position.x,
    y: position.y,
    width: size.width,
    height: size.height,
    sizeKind: "inner",
  };
}

export async function captureWindowPosition(
  window: Window,
): Promise<WindowPoint> {
  const position = await window.outerPosition();
  return {
    x: position.x,
    y: position.y,
  };
}
