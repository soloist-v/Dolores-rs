<script lang="ts">
  import { createAttachmentId } from "../composer/utils";
  import { fileNameFromPath } from "../composer/utils";
  import { FALLBACK_WORKSPACE_OPENERS } from "../settings/utils";
  import SessionContextMenu from "../sessions/SessionContextMenu.svelte";
  import DeleteSessionDialog from "../sessions/DeleteSessionDialog.svelte";
  import RenameSessionDialog from "../sessions/RenameSessionDialog.svelte";
  import TruncateConversationDialog from "../chat/TruncateConversationDialog.svelte";
  import ProjectPickerDialog from "../composer/ProjectPickerDialog.svelte";
  import SessionReferencePickerDialog from "../composer/SessionReferencePickerDialog.svelte";
  import FileReferencePickerDialog from "../composer/FileReferencePickerDialog.svelte";
  import AddProjectDialog from "../sessions/AddProjectDialog.svelte";
  import ProjectWorkspaceDialog from "../sessions/ProjectWorkspaceDialog.svelte";
  import StartupProgressDialog from "./StartupProgressDialog.svelte";
  import ErrorToast from "./ErrorToast.svelte";
  import type { SidecarController } from "../../state/controller";
  let { app }: { app: SidecarController } = $props();
</script>

{#if app.sessionMenu}<SessionContextMenu
    menu={app.sessionMenu}
    openers={app.settings?.workspaceOpeners ?? FALLBACK_WORKSPACE_OPENERS}
    openWorkspaceWith={(session, openerId) =>
      void app.openSessionWorkspaceWith(session, openerId)}
    openInNewWindow={(session) => void app.openSessionInNewWindow(session)}
    requestRename={(session) => {
      app.setSessionMenu(null);
      app.setRenameSessionTitle(session.title);
      app.setRenameSessionCandidate(session);
    }}
    requestManagement={(session) => {
      app.setSessionMenu(null);
      app.setView({
        name: "sessionManagement",
        session,
        tab: "resources",
        origin: app.view.name === "chat" ? "chat" : "sessions",
      });
    }}
    requestStop={(session) => void app.stopSessionAgent(session)}
    stoppingSessionId={app.stoppingSessionId}
    requestDelete={(session) => {
      app.setSessionMenu(null);
      app.setDeleteWorkspace(false);
      app.setDeleteSessionCandidate(session);
    }}
  ></SessionContextMenu>{/if}

{#if app.deleteSessionCandidate}<DeleteSessionDialog
    deleteWorkspace={app.deleteWorkspace}
    session={app.deleteSessionCandidate}
    setDeleteWorkspace={app.setDeleteWorkspace}
    onCancel={() => {
      app.setDeleteSessionCandidate(null);
      app.setDeleteWorkspace(false);
    }}
    onConfirm={() =>
      void app.deleteSession(app.deleteSessionCandidate!, app.deleteWorkspace)}
  ></DeleteSessionDialog>{/if}

{#if app.renameSessionCandidate}<RenameSessionDialog
    session={app.renameSessionCandidate}
    title={app.renameSessionTitle}
    setTitle={app.setRenameSessionTitle}
    onCancel={() => {
      app.setRenameSessionCandidate(null);
      app.setRenameSessionTitle("");
    }}
    onConfirm={() =>
      void app.renameSession(
        app.renameSessionCandidate!,
        app.renameSessionTitle,
      )}
  ></RenameSessionDialog>{/if}

{#if app.pendingTruncate}<TruncateConversationDialog
    item={app.pendingTruncate}
    busy={app.truncating}
    onCancel={() => app.setPendingTruncate(null)}
    onConfirm={() => void app.handleConfirmTruncate(app.pendingTruncate!)}
  ></TruncateConversationDialog>{/if}

{#if app.referencePicker?.kind === "project" && app.view.name === "sessions"}<ProjectPickerDialog
    current={app.projectContext}
    onCancel={() => app.setReferencePicker(null)}
    onSelect={(project) => {
      app.setProjectContext(project);
      app.setNewSessionWorkspace(null);
      app.setReferencePicker(null);
      window.requestAnimationFrame(() =>
        app.composerTextareaRef.current?.focus(),
      );
    }}
  ></ProjectPickerDialog>{/if}

{#if app.referencePicker?.kind === "session"}<SessionReferencePickerDialog
    excludeSessionIds={[
      ...(app.activeSessionId ? [app.activeSessionId] : []),
      ...Object.values(app.composerDocument.resources).flatMap((resource) =>
        resource.kind === "conversation_reference" ? [resource.sessionId] : [],
      ),
    ]}
    onCancel={() => app.setReferencePicker(null)}
    onSelect={(session) => {
      app.addSessionReference(session);
      app.setReferencePicker(null);
    }}
  ></SessionReferencePickerDialog>{/if}

{#if app.referencePicker?.kind === "workspace"}<FileReferencePickerDialog
    initialPath={app.newSessionWorkspace ?? app.projectContext?.path ?? ""}
    mode="directory"
    onCancel={() => app.setReferencePicker(null)}
    onSelect={(paths) => {
      if (paths[0]) app.setNewSessionWorkspace(paths[0]);
      app.setReferencePicker(null);
    }}
  />{/if}

{#if app.referencePicker?.kind === "file" || app.referencePicker?.kind === "directory"}<FileReferencePickerDialog
    initialPath={app.view.name === "chat" ? app.view.session.workspace : ""}
    mode={app.referencePicker.kind}
    onCancel={() => app.setReferencePicker(null)}
    onSelect={(paths) => {
      app.addComposerReferences(
        paths.map((path) => ({
          id: createAttachmentId(),
          kind:
            app.referencePicker!.kind === "directory" ? "directory" : "file",
          label: fileNameFromPath(path),
          path,
        })),
      );
      app.setReferencePicker(null);
    }}
  ></FileReferencePickerDialog>{/if}

{#if app.addProjectDraft}<AddProjectDialog
    draft={app.addProjectDraft}
    saving={app.creatingProject}
    onCancel={() => app.setAddProjectDraft(null)}
    onChange={app.setAddProjectDraft}
    onConfirm={() => void app.saveNewProject(app.addProjectDraft!)}
  ></AddProjectDialog>{/if}

{#if app.projectWorkspaceCandidate}<ProjectWorkspaceDialog
    project={app.projectWorkspaceCandidate}
    onCancel={() => app.setProjectWorkspaceCandidate(null)}
    onConfirm={(workspace) =>
      app.confirmHomeProjectWorkspace(
        app.projectWorkspaceCandidate!,
        workspace,
      )}
  ></ProjectWorkspaceDialog>{/if}

{#if app.startupProgress && app.visibleStartupRequestId === app.startupProgress.requestId}<StartupProgressDialog
    progress={app.startupProgress}
  ></StartupProgressDialog>{/if}

{#if app.error}<ErrorToast
    message={app.error}
    onClose={() => app.setError(null)}
  ></ErrorToast>{/if}
