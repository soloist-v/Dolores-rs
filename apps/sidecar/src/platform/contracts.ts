import { Window } from "@tauri-apps/api/window";

export type ResizeDirection = Parameters<Window["startResizeDragging"]>[0];

export type SidecarWindowState = {
  bubblePosition?: { x: number; y: number };
};

export type PersistedSidecarWindowState = {
  mode?: "main" | "bubble";
  main?: WindowBounds;
  mainMaximized?: boolean;
  bubblePosition?: WindowPoint;
};

export type WindowBounds = {
  x: number;
  y: number;
  width: number;
  height: number;
  /** Missing on legacy settings, whose dimensions include the native frame. */
  sizeKind?: "inner" | "outer";
};

export type WindowPoint = {
  x: number;
  y: number;
};
