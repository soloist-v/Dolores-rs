<script lang="ts">
  import type { ComposerMentionOption } from "../../api/contracts/composer";
  import ProjectFolderIcon from "../sessions/ProjectFolderIcon.svelte";
  import { MessageSquare } from "@lucide/svelte";
  import { Image } from "@lucide/svelte";
  import { FolderOpen } from "@lucide/svelte";
  import { File } from "@lucide/svelte";

  let { option }: { option: ComposerMentionOption } = $props();
</script>

<span
  class="grid size-7 shrink-0 place-items-center rounded-md bg-zinc-900 text-zinc-400"
>
  {#if option.kind === "project-picker"}<ProjectFolderIcon
    ></ProjectFolderIcon>{:else}{#if option.kind === "session-picker"}<MessageSquare
        size={14}
        aria-hidden="true"
      ></MessageSquare>{:else}{#if option.kind === "image-picker"}<Image
          size={14}
          aria-hidden="true"
        ></Image>{:else}{#if option.kind === "directory-picker"}<FolderOpen
            size={14}
            aria-hidden="true"
          ></FolderOpen>{:else}<File size={14} aria-hidden="true"
          ></File>{/if}{/if}{/if}{/if}
</span>
