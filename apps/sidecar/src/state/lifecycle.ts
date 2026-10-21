import type { SidecarController } from "./controller";
import { installAppearance } from "./appearance";
import { installSessionsLifecycle } from "../features/sessions/lifecycle";
import { installChatLifecycle } from "../features/chat/lifecycle";
import { installComposerLifecycle } from "../features/composer/lifecycle";
import { installNotifications } from "./notifications";
import { installDesktopLifecycle } from "../platform/lifecycle";
export function installAppLifecycle(app: SidecarController) {
  installAppearance(app);
  installSessionsLifecycle(app);
  installChatLifecycle(app);
  installComposerLifecycle(app);
  installNotifications(app);
  installDesktopLifecycle(app);
}
