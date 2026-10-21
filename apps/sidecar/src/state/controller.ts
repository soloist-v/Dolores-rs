import type { SidecarActions } from "./actionContracts";
import { createAppState } from "./appState.svelte";
import { createSessionActions } from "../features/sessions/actions";
import { createStreamActions } from "../features/chat/streamActions";
import { createRunActions } from "../features/chat/runActions";
import { createNotificationActions } from "./notificationActions";
import { createComposerActions } from "../features/composer/actions";
import { createDesktopActions } from "../platform/actions";
import { createChatActions } from "../features/chat/actions";
import { createSettingsActions } from "../features/settings/actions";
import { installAppLifecycle } from "./lifecycle";
export type SidecarController = ReturnType<typeof createAppState> &
  SidecarActions;
export function createSidecarController(): SidecarController {
  let app: SidecarController;
  app = createAppState(() => app) as SidecarController;
  Object.assign(
    app,
    createSessionActions(app),
    createStreamActions(app),
    createRunActions(app),
    createNotificationActions(app),
    createComposerActions(app),
    createDesktopActions(app),
    createChatActions(app),
    createSettingsActions(app),
  );
  installAppLifecycle(app);
  return app;
}
