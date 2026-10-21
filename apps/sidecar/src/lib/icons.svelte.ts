import { desktopApi as api } from "../platform/operations";
import { isDesktop } from "../platform/desktop";
import type { WorkspaceIconCatalogEntry } from "../api/contracts/settings";
let entries = $state<WorkspaceIconCatalogEntry[]>([]);
let loading: Promise<void> | undefined;
export function workspaceIconCatalog() {
  if (!isDesktop) return entries;
  if (!loading)
    loading = api
      .listWorkspaceOpenerIcons()
      .then((result) => {
        const merged = new Map(entries.map((entry) => [entry.value, entry]));
        result.forEach((entry) => merged.set(entry.value, entry));
        entries = [...merged.values()];
      })
      .catch(() => {
        loading = undefined;
      });
  return entries;
}
export function rememberWorkspaceIcon(entry: WorkspaceIconCatalogEntry) {
  entries = [
    ...entries.filter((existing) => existing.value !== entry.value),
    entry,
  ];
}
