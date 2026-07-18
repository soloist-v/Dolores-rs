export function visibleSettingsTabCount(
  tabWidths: readonly number[],
  moreWidth: number,
  availableWidth: number,
  gap: number,
): number {
  const widths = tabWidths.map((width) => Math.max(0, width));
  const safeGap = Math.max(0, gap);
  const available = Math.max(0, availableWidth);
  const allTabsWidth =
    widths.reduce((total, width) => total + width, 0) +
    Math.max(0, widths.length - 1) * safeGap;

  if (allTabsWidth <= available + 0.5) {
    return widths.length;
  }

  let usedWidth = Math.max(0, moreWidth);
  let visibleCount = 0;
  for (const width of widths) {
    const nextWidth = usedWidth + safeGap + width;
    if (nextWidth > available + 0.5) {
      break;
    }
    usedWidth = nextWidth;
    visibleCount += 1;
  }
  return visibleCount;
}
