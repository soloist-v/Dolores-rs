import type {
  AcquireWorkspaceOpenerIconParameters,
  AckMainWindowHealthParameters,
  BeginSessionWindowDragParameters,
  FocusSessionWindowParameters,
  OpenSessionWindowParameters,
  SaveSidecarWindowStateParameters,
  PopupBubbleMenuParameters,
  OpenSessionWorkspaceWithParameters,
} from "../api/contracts/requests";
import { desktopRequest as apiRequest } from "./request";

import type {
  PersistedSidecarWindowState,
  WindowPoint,
} from "../platform/contracts";

/** Commands requiring a desktop shell; browser clients never issue these. */
import type { WorkspaceIconCatalogEntry } from "../api/contracts/settings";
export const desktopApi = {
  enterBubbleMode: (
    anchor?: WindowPoint,
  ): Promise<PersistedSidecarWindowState> =>
    apiRequest<PersistedSidecarWindowState>("enter_bubble_mode", {
      anchor: anchor ?? null,
    }),
  ackBubbleWindowHealth: (
    parameters: AckMainWindowHealthParameters,
  ): Promise<void> => apiRequest<void>("ack_bubble_window_health", parameters),
  syncBubbleState: (running: boolean): Promise<void> =>
    apiRequest<void>("sync_bubble_state", { running }),
  acquireWorkspaceOpenerIcon: (
    parameters: AcquireWorkspaceOpenerIconParameters,
  ): Promise<WorkspaceIconCatalogEntry> =>
    apiRequest<WorkspaceIconCatalogEntry>(
      "acquire_workspace_opener_icon",
      parameters,
    ),
  listWorkspaceOpenerIcons: (): Promise<WorkspaceIconCatalogEntry[]> =>
    apiRequest<WorkspaceIconCatalogEntry[]>("list_workspace_opener_icons"),
  ackMainWindowHealth: (
    parameters: AckMainWindowHealthParameters,
  ): Promise<void> => apiRequest<void>("ack_main_window_health", parameters),
  beginSessionWindowDrag: (
    parameters: BeginSessionWindowDragParameters,
  ): Promise<boolean> =>
    apiRequest<boolean>("begin_session_window_drag", parameters),
  focusSessionWindow: (
    parameters: FocusSessionWindowParameters,
  ): Promise<boolean> =>
    apiRequest<boolean>("focus_session_window", parameters),
  loadSidecarWindowState: (): Promise<PersistedSidecarWindowState> =>
    apiRequest<PersistedSidecarWindowState>("load_sidecar_window_state"),
  restoreMainWindowState: (): Promise<PersistedSidecarWindowState> =>
    apiRequest<PersistedSidecarWindowState>("restore_main_window_state"),
  openSessionWindow: (parameters: OpenSessionWindowParameters): Promise<void> =>
    apiRequest<void>("open_session_window", parameters),
  saveSidecarWindowState: (
    parameters: SaveSidecarWindowStateParameters,
  ): Promise<void> => apiRequest<void>("save_sidecar_window_state", parameters),
  showMainWindowRecovering: (): Promise<boolean> =>
    apiRequest<boolean>("show_main_window_recovering"),
  popupBubbleMenu: (parameters: PopupBubbleMenuParameters): Promise<void> =>
    apiRequest<void>("popup_bubble_menu", parameters),
  openSessionWorkspaceWith: (
    parameters: OpenSessionWorkspaceWithParameters,
  ): Promise<void> =>
    apiRequest<void>("open_session_workspace_with", parameters),
};
