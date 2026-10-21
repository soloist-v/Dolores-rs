import {
  isBubbleWindow,
  prepareBubbleWindow,
  appWindow,
  isSessionWindow,
} from "./windows";
import { onMount } from "svelte";
import type { SidecarController } from "../state/controller";
export function installDesktopLifecycle(app: SidecarController) {
  onMount(() => {
    if (isBubbleWindow) {
      void prepareBubbleWindow(appWindow);
      const cleanup = app.setupSidecarWindowStatePersistence();
      return () => {
        cleanup.then((dispose) => dispose()).catch(() => {});
      };
    }
    if (isSessionWindow) {
      void app.refreshSettingsOverview(false);
      return;
    }
    void app.restoreSidecarWindowState();
    const cleanup = app.setupSidecarWindowStatePersistence();
    void app.restoreSessionPageSize();
    void app.refreshSettingsOverview(false);
    return () => {
      cleanup.then((dispose) => dispose()).catch(() => {});
    };
  });
}
