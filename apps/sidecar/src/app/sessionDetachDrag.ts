export type ScreenPoint = {
  x: number;
  y: number;
};

export type ScreenBounds = {
  left: number;
  top: number;
  width: number;
  height: number;
};

export const SESSION_DETACH_DRAG_THRESHOLD = 8;

export function hasPassedSessionDetachThreshold(
  origin: ScreenPoint,
  point: ScreenPoint,
  threshold = SESSION_DETACH_DRAG_THRESHOLD,
): boolean {
  return Math.hypot(point.x - origin.x, point.y - origin.y) >= threshold;
}

export function isScreenPointOutsideBounds(
  point: ScreenPoint,
  bounds: ScreenBounds,
): boolean {
  return (
    point.x < bounds.left ||
    point.y < bounds.top ||
    point.x >= bounds.left + bounds.width ||
    point.y >= bounds.top + bounds.height
  );
}
