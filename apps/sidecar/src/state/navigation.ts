import type { SessionSummary } from "../api/contracts/sessions";
import type { ChildSessionSummary } from "../api/contracts/sessions";
import type { SessionManagementTab } from "../api/contracts/sessions";
import type { SessionManagementOrigin } from "../api/contracts/sessions";

export type MainViewState =
  | { name: "sessions" }
  | { name: "chat"; session: SessionSummary }
  | {
      name: "sessionManagement";
      session: SessionSummary;
      tab: SessionManagementTab;
      origin: SessionManagementOrigin;
    }
  | {
      name: "childTimeline";
      parent: SessionSummary;
      child: ChildSessionSummary;
      managementOrigin: SessionManagementOrigin;
    };

export type ViewState =
  MainViewState | { name: "settings"; previous: MainViewState };
