import { THEME_STORAGE_KEY } from "../app/theme";
import { PROJECT_COLLAPSE_STORAGE_KEY } from "../app/homeProjects";
import { watch } from "../lib/reactivity.svelte";
import type { SidecarController } from "./controller";
export function installAppearance(app: SidecarController) {
  watch(
    () => [app.view],
    () => {
      app.viewRef.current = app.view;
    },
  );

  watch(
    () => [app.theme],
    () => {
      window.localStorage.setItem(THEME_STORAGE_KEY, app.theme);
    },
  );

  watch(
    () => [app.projectCollapseOverrides],
    () => {
      window.localStorage.setItem(
        PROJECT_COLLAPSE_STORAGE_KEY,
        JSON.stringify(app.projectCollapseOverrides),
      );
    },
  );

  watch(
    () => [app.error],
    () => {
      if (!app.error) {
        return;
      }
      const timeout = window.setTimeout(() => app.setError(null), 15000);
      return () => window.clearTimeout(timeout);
    },
  );

  watch(
    () => [app.sessionMenu],
    () => {
      if (!app.sessionMenu) {
        return;
      }
      function closeMenu() {
        app.setSessionMenu(null);
      }
      window.addEventListener("mousedown", closeMenu);
      window.addEventListener("keydown", closeMenu);
      return () => {
        window.removeEventListener("mousedown", closeMenu);
        window.removeEventListener("keydown", closeMenu);
      };
    },
  );
}
