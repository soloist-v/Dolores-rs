<script lang="ts">
  import { isDesktop } from "../../platform/desktop";
  import { isBubbleWindow } from "../../platform/windows";
  import { isSessionWindow } from "../../platform/windows";
  import BubbleView from "./BubbleView.svelte";
  import WindowResizeHandles from "./WindowResizeHandles.svelte";
  import WindowTitleBar from "./WindowTitleBar.svelte";
  import { ArrowLeft } from "@lucide/svelte";
  import SettingsTabs from "../settings/SettingsTabs.svelte";
  import WorkspaceOpenButton from "./WorkspaceOpenButton.svelte";
  import SessionBrowserButton from "./SessionBrowserButton.svelte";
  import { FALLBACK_WORKSPACE_OPENERS } from "../settings/utils";
  import SessionActionsMenu from "../shared/SessionActionsMenu.svelte";
  import { RefreshCw } from "@lucide/svelte";
  import EmptyState from "../shared/EmptyState.svelte";
  import SessionListView from "../sessions/SessionListView.svelte";
  import SessionManagementView from "../sessions/SessionManagementView.svelte";
  import ReadOnlyChildTimelineView from "../chat/ReadOnlyChildTimelineView.svelte";
  import ChatView from "../chat/ChatView.svelte";
  import Composer from "../composer/Composer.svelte";
  import AppDialogs from "./AppDialogs.svelte";
  import AgentManagementView from "../agents/AgentManagementView.svelte";
  import { createSidecarController } from "../../state/controller";
  const app = createSidecarController();
</script>

{#if isBubbleWindow}<BubbleView
    hasRunningSession={app.sessions.some(
      (session) => session.status === "running",
    )}
    restore={() => void app.exitBubbleMode()}
  ></BubbleView>{:else}{@const renderedView = app.view}
  <main
    class="sidecar-shell flex h-screen w-screen flex-col overflow-hidden bg-zinc-950 text-zinc-100"
    data-dolores-app-ready="true"
    data-theme={app.theme === "light-glass" ? "light" : app.theme}
    data-glass-style={app.theme === "light-glass" ? "light-glass" : undefined}
    oncontextmenu={(event) => event.preventDefault()}
  >
    <WindowResizeHandles></WindowResizeHandles>

    <WindowTitleBar
      openAgents={() => {
        const previous =
          app.view.name === "settings" ? app.view.previous : app.view;
        if (previous.name !== "agents")
          app.setView({ name: "agents", previous });
      }}
      activeAgentCount={app.agentOverview.activeCount}
      agentsOpen={renderedView.name === "agents"}
      enterBubbleMode={(anchor) => void app.enterBubbleMode(anchor)}
      goHome={() => {
        app.setView({ name: "sessions" });
        app.clearTimelineSession();
      }}
      isHome={renderedView.name === "sessions"}
      sessionWindow={isSessionWindow}
      openSettings={() => void app.openSettings()}
      setTheme={app.setTheme}
      theme={app.theme}
    ></WindowTitleBar>

    {#if renderedView.name !== "sessions"}<header
        class={`sidecar-toolbar flex h-10 shrink-0 items-center gap-2 border-b border-zinc-800 px-2 ${renderedView.name === "settings" ? "settings-navigation-header" : ""}`}
      >
        {#if !(isSessionWindow && renderedView.name === "chat")}<button
            type="button"
            class={`grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100 ${renderedView.name === "settings" ? "settings-navigation-back" : ""}`}
            title="Back"
            aria-label="Back"
            onclick={() => {
              if (renderedView.name === "settings") {
                app.setView(renderedView.previous);
              } else if (renderedView.name === "agents") {
                const previous = renderedView.previous;
                app.setView(previous);
                if (previous.name === "chat")
                  void app.refreshChatSession(previous.session.id, true);
              } else if (renderedView.name === "childTimeline") {
                app.setView({
                  name: "sessionManagement",
                  session: renderedView.parent,
                  tab: "childSessions",
                  origin: renderedView.managementOrigin,
                });
              } else if (renderedView.name === "sessionManagement") {
                if (renderedView.origin === "chat") {
                  const session = renderedView.session;
                  app.setView({ name: "chat", session });
                  void app.refreshChatSession(session.id, true);
                } else {
                  app.setView({ name: "sessions" });
                }
              } else {
                app.setView({ name: "sessions" });
                app.clearTimelineSession();
              }
            }}
          >
            <ArrowLeft size={15} strokeWidth={2} aria-hidden="true"></ArrowLeft>
          </button>{/if}

        {#if renderedView.name === "settings"}<SettingsTabs
            activeTab={app.settingsTab}
            onChange={app.setSettingsTab}
          ></SettingsTabs>{:else}<div
            class="min-w-0 flex-1 truncate text-sm font-medium"
            title={renderedView.name === "chat"
              ? renderedView.session.title
              : undefined}
          >
            {app.title}
          </div>{/if}

        {#if renderedView.name === "chat" || renderedView.name === "childTimeline" || renderedView.name === "sessionManagement"}
          <SessionBrowserButton
            sessionId={renderedView.name === "childTimeline"
              ? renderedView.child.id
              : renderedView.session.id}
            onError={app.setError}
          />
        {/if}

        {#if isDesktop && renderedView.name === "chat" && renderedView.session.workspace.trim()}<WorkspaceOpenButton
            openers={app.settings?.workspaceOpeners ??
              FALLBACK_WORKSPACE_OPENERS}
            onOpen={(openerId) =>
              void app.openSessionWorkspaceWith(renderedView.session, openerId)}
          ></WorkspaceOpenButton>{/if}

        {#if renderedView.name === "chat"}<SessionActionsMenu
            onOpenManagement={() =>
              app.setView({
                name: "sessionManagement",
                session: renderedView.session,
                tab: "resources",
                origin: "chat",
              })}
          ></SessionActionsMenu>{/if}

        {#if renderedView.name === "settings"}<button
            type="button"
            class="settings-navigation-refresh grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800 disabled:opacity-60"
            title="Refresh settings"
            aria-label="Refresh settings"
            onclick={() => void app.openSettings()}
            disabled={app.loadingSettings}
          >
            <RefreshCw size={14} aria-hidden="true"></RefreshCw>
          </button>{/if}

        {#if renderedView.name === "sessionManagement" || renderedView.name === "childTimeline"}<button
            type="button"
            class="grid size-7 place-items-center rounded border border-zinc-700 text-zinc-300 hover:bg-zinc-800"
            title="Refresh"
            aria-label="Refresh"
            onclick={() =>
              app.setSessionViewRefreshKey((current) => current + 1)}
          >
            <RefreshCw size={14} aria-hidden="true"></RefreshCw>
          </button>{/if}
      </header>{/if}

    {#if renderedView.name === "agents"}
      <AgentManagementView state={app.agentOverview} theme={app.theme} />
    {:else}{#if isSessionWindow && renderedView.name === "sessions"}<section
          class="min-h-0 flex-1 overflow-auto px-3 py-4"
        >
          <EmptyState
            text={app.dedicatedSessionUnavailable
              ? "Session unavailable"
              : "Loading session..."}
          ></EmptyState>
        </section>{:else}{#if renderedView.name === "sessions"}<SessionListView
            loading={app.loadingSessions}
            loadingProjects={app.loadingProjects}
            onSessionContextMenu={(event, session) => {
              event.preventDefault();
              app.setSessionMenu({
                x: event.clientX,
                y: event.clientY,
                session,
              });
            }}
            query={app.query}
            recentSessions={app.sessions}
            projects={app.projects}
            projectSessions={app.projectSessions}
            projectCollapseOverrides={app.projectCollapseOverrides}
            setQuery={(value) => {
              app.setQuery(value);
            }}
            loadMoreProjectSessions={(projectId) =>
              void app.loadMoreProjectSessions(projectId)}
            toggleProject={app.toggleProjectGroup}
            chooseProjectWorkspace={app.setProjectWorkspaceCandidate}
            addSessionContext={app.addHomeSessionContext}
            openSession={(session) => void app.openSession(session)}
            openSessionInNewWindow={(session) =>
              void app.openSessionInNewWindow(session)}
            dragSessionInNewWindow={app.dragSessionInNewWindow}

          ></SessionListView>{:else}{#if renderedView.name === "settings"}{#await import("../settings/SettingsView.svelte")}<EmptyState
                text="Loading settings..."
              />{:then { default: SettingsView }}<SettingsView
                activeTab={app.settingsTab}
                deleteMcpServer={(server) => void app.deleteMcpServer(server)}
                installMcpServer={() => app.installMcpServer()}
                overview={app.settings}
                loading={app.loadingSettings}
                saving={app.savingSettings}
                saveConfigSettings={(request) =>
                  void app.saveConfigSettings(request)}
                saveCoreConfig={app.saveCoreConfig}
                saveDesktopSettings={app.saveDesktopSettings}
                deleteModel={app.deleteModel}
                deleteProvider={app.deleteProvider}
                saveModel={app.saveModel}
                saveMcpServer={(request) => void app.saveMcpServer(request)}
                saveProvider={app.saveProvider}
                saveRule={(request) => void app.saveRule(request)}
                deleteRule={(id) => void app.deleteRule(id)}
                setDefaultModel={(id) => void app.setDefaultModel(id)}
                setMcpServerEnabled={(server, enabled) =>
                  void app.setMcpServerEnabled(server, enabled)}

              ></SettingsView>{/await}{:else}{#if renderedView.name === "sessionManagement"}<SessionManagementView
                activeTab={renderedView.tab}
                childSessionOffset={app.childSessionOffset}
                refreshKey={app.sessionViewRefreshKey}
                session={renderedView.session}
                onChildSessionOffsetChange={app.setChildSessionOffset}
                onTabChange={(tab) => {
                  if (
                    tab === "childSessions" &&
                    renderedView.tab !== "childSessions"
                  ) {
                    app.setChildSessionOffset(0);
                  }
                  app.setView({
                    name: "sessionManagement",
                    session: renderedView.session,
                    tab,
                    origin: renderedView.origin,
                  });
                }}
                openChild={(child) =>
                  app.setView({
                    name: "childTimeline",
                    parent: renderedView.session,
                    child,
                    managementOrigin: renderedView.origin,
                  })}

              ></SessionManagementView>{:else}{#if renderedView.name === "childTimeline"}<ReadOnlyChildTimelineView
                  child={renderedView.child}
                  refreshKey={app.sessionViewRefreshKey}
                  theme={app.theme}
                ></ReadOnlyChildTimelineView>{:else}<ChatView
                  autoFollowRequestKey={app.autoFollowRequestKey}
                  contextRecovery={app.contextRecoverySnapshots[
                    renderedView.session.id
                  ] ?? null}
                  run={app.timelineWindow.run}
                  runFailure={app.timelineWindow.run?.resolution?.kind ===
                  "failed"
                    ? {
                        type: "completionError",
                        message:
                          app.timelineWindow.run.resolution.detail.message,
                      }
                    : (app.agentRunFailures[renderedView.session.id] ?? null)}
                  runIsRunning={app.activeSessionRunning ||
                    app.resumingSessionId === renderedView.session.id}
                  hasOlder={app.hasOlderTimeline}
                  firstItemIndex={app.timelineWindow.firstItemIndex}
                  loading={app.loadingTimeline}
                  loadingOlder={app.loadingOlderTimeline}
                  loadOlder={() => app.loadOlderTimeline(renderedView.session)}
                  olderError={app.timelineWindow.olderError}
                  session={renderedView.session}
                  streamPreview={app.streamPreview}
                  theme={app.theme}
                  timeline={app.timeline}
                  onRequestTruncate={(item) => app.setPendingTruncate(item)}
                  onContinueFromTail={() => void app.handleResumeSession()}
                ></ChatView>{/if}{/if}{/if}{/if}{/if}{/if}

    <Composer {app} />
    <AppDialogs {app} />
  </main>{/if}
