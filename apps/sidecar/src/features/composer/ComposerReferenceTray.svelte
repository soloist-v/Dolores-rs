<script lang="ts">
  import type { ProjectContext } from "../../api/contracts/composer";
  import type { ComposerReference } from "../../api/contracts/composer";
  import ProjectFolderIcon from "../sessions/ProjectFolderIcon.svelte";
  import { X } from "@lucide/svelte";
  import { MessageSquare } from "@lucide/svelte";
  import { FolderOpen } from "@lucide/svelte";
  import { File } from "@lucide/svelte";

  let {
    showProjectPicker,
    project,
    references,
    openProjectPicker,
    removeProject,
    removeReference,
  }: {
    showProjectPicker: boolean;
    project: ProjectContext | null;
    references: ComposerReference[];
    openProjectPicker: () => void;
    removeProject: () => void;
    removeReference: (id: string) => void;
  } = $props();
</script>

{#if !showProjectPicker && references.length === 0}{:else}<div
    class="attachment-tray"
    aria-label="Context references"
  >
    {#if showProjectPicker}<div
        class={`attachment-pill project-context-pill${project ? "" : " is-placeholder"}`}
        title={project?.path ?? project?.label ?? "Select a project"}
      >
        <button
          type="button"
          class="project-context-trigger"
          aria-label={project
            ? `Change project ${project.label}`
            : "Select project"}
          onclick={openProjectPicker}
        >
          <ProjectFolderIcon expanded={Boolean(project)}></ProjectFolderIcon>

          <span>{project?.label ?? "Select project"}</span>
        </button>

        {#if project}<button
            type="button"
            title="Clear project selection"
            aria-label={`Clear project ${project.label}`}
            onclick={removeProject}
          >
            <X size={12} aria-hidden="true"></X>
          </button>{/if}
      </div>{/if}

    {#each references as reference (reference.id)}<div
        class="attachment-pill"
        title={reference.sessionId || reference.path || reference.label}
      >
        {#if reference.kind === "session"}<MessageSquare
            size={13}
            aria-hidden="true"

          ></MessageSquare>{:else}{#if reference.kind === "directory"}<FolderOpen
              size={13}
              aria-hidden="true"
            ></FolderOpen>{:else}<File size={13} aria-hidden="true"
            ></File>{/if}{/if}

        <span>{reference.label}</span>

        <button
          type="button"
          title="Remove reference"
          aria-label={`Remove ${reference.label}`}
          onclick={() => removeReference(reference.id)}
        >
          <X size={12} aria-hidden="true"></X>
        </button>
      </div>{/each}
  </div>{/if}
