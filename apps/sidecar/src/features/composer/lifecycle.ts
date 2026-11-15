import { watch } from "../../lib/reactivity.svelte";
import type { SidecarController } from "../../state/controller";
export function installComposerLifecycle(app: SidecarController) {
  watch(
    () => [app.composerBusy],
    () => {
      app.composerBusyRef.current = app.composerBusy;
    },
  );

  watch(
    () => [app.activeSessionId, app.composerBusy],
    () => {
      if (!app.activeSessionId || !app.composerBusy) {
        return;
      }
      void app.refreshChatSession(app.activeSessionId!, true);
      const interval = window.setInterval(() => {
        void app.refreshChatSession(app.activeSessionId!, true);
      }, 1500);
      return () => window.clearInterval(interval);
    },
  );
}
