export type TextInsertionRange = {
  start: number;
  end: number;
};

export function insertWorkspaceCommandPath(
  current: string,
  path: string,
  range: TextInsertionRange | null,
): { value: string; caret: number } {
  const start = range ? clamp(range.start, 0, current.length) : current.length;
  const end = range ? clamp(range.end, start, current.length) : current.length;
  const value = `${current.slice(0, start)}${path}${current.slice(end)}`;
  return { value, caret: start + path.length };
}

function clamp(value: number, minimum: number, maximum: number): number {
  return Math.min(Math.max(value, minimum), maximum);
}
