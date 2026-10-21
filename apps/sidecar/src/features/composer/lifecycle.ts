import { resizeComposerTextarea, revokeAttachmentPreview } from "./utils";
import { watch } from "../../lib/reactivity.svelte";
import { onMount } from "svelte";
import type { SidecarController } from "../../state/controller";
export function installComposerLifecycle(app: SidecarController) {
  watch(
    () => [app.draft, app.view.name],
    () => {
      resizeComposerTextarea(app.composerTextareaRef.current);
    },
  );

  onMount(() => {
    function resizeComposerOnWindowChange() {
      resizeComposerTextarea(app.composerTextareaRef.current);
    }
    window.addEventListener("resize", resizeComposerOnWindowChange);
    return () =>
      window.removeEventListener("resize", resizeComposerOnWindowChange);
  });

  watch(
    () => [app.attachments],
    () => {
      app.attachmentsRef.current = app.attachments;
    },
  );

  onMount(() => {
    return () => {
      for (const attachment of app.attachmentsRef.current) {
        revokeAttachmentPreview(attachment);
      }
    };
  });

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
