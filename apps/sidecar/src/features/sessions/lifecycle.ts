import { reconcileProjectSessionPages } from "../../app/homeProjects";
import { errorMessage } from "../../lib/format";
import {
  isBubbleWindow,
  isSessionWindow,
  sessionWindowId,
} from "../../platform/windows";
import { watch } from "../../lib/reactivity.svelte";
import { onMount } from "svelte";
import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
export function installSessionsLifecycle(app: SidecarController) {
  watch(
    () => [app.sessions],
    () => {
      app.commitProjectSessionPages((current) =>
        reconcileProjectSessionPages(current, app.sessions),
      );
    },
  );

  watch(
    () => [app.query, app.sessionPageSize, app.sessionPageSizeLoaded],
    () => {
      if (isBubbleWindow || isSessionWindow || !app.sessionPageSizeLoaded) {
        return;
      }
      app.sessionPageSizeRef.current = app.sessionPageSize;
      app.sessionQueryRef.current = app.query;
      // Invalidate an older in-flight page immediately. The replacement query
      // may be debounced, but stale results should never flash after the user
      // has already changed the search text or page.
      app.homeSessionRefresh.invalidate();
      const timer = window.setTimeout(
        () => void app.refreshSessions(),
        app.query.trim() ? 250 : 0,
      );
      return () => window.clearTimeout(timer);
    },
  );

  watch(
    () => [app.settings?.sessionPageSize, app.sessionPageSizeLoaded],
    () => {
      if (!app.settings || !app.sessionPageSizeLoaded) {
        return;
      }
      if (app.sessionPageSizeRef.current === app.settings.sessionPageSize) {
        return;
      }
      app.sessionPageSizeRef.current = app.settings.sessionPageSize;
      app.setSessionPageSize(app.settings.sessionPageSize);
    },
  );

  onMount(() => {
    if (!sessionWindowId) {
      return;
    }
    app.dedicatedSessionLoadRef.current += 1;
    const requestId = app.dedicatedSessionLoadRef.current;
    void api
      .loadSessionSummary({
        sessionId: sessionWindowId,
      })
      .then((session) => {
        if (app.dedicatedSessionLoadRef.current === requestId) {
          app.setDedicatedSessionUnavailable(false);
          return app.openSession(session);
        }
      })
      .catch((caught) => {
        if (app.dedicatedSessionLoadRef.current === requestId) {
          app.setDedicatedSessionUnavailable(true);
          app.setError(errorMessage(caught));
          app.setLoadingSessions(false);
        }
      });
    return () => {
      if (app.dedicatedSessionLoadRef.current === requestId) {
        app.dedicatedSessionLoadRef.current += 1;
      }
    };
  });
}
