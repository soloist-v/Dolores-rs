export const THEME_STORAGE_KEY = "dolores-sidecar-theme";
export const DEFAULT_APP_THEME = "light-glass";

const APP_THEMES = [
  "dark",
  "light",
  "glass",
  "light-glass",
] as const;

export type AppTheme = (typeof APP_THEMES)[number];

export function parseAppTheme(value: string | null): AppTheme {
  if (value === "graphite") {
    return "dark";
  }
  if (value === "ios26-glass") {
    return "light-glass";
  }
  return APP_THEMES.some((theme) => theme === value)
    ? (value as AppTheme)
    : DEFAULT_APP_THEME;
}

export function readStoredAppTheme(storage: Pick<Storage, "getItem">): AppTheme {
  return parseAppTheme(storage.getItem(THEME_STORAGE_KEY));
}
