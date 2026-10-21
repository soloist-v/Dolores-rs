<script lang="ts">
  import type { ProviderSettings } from "../../api/contracts/settings";
  import { ChevronRight } from "@lucide/svelte";
  import { Plus } from "@lucide/svelte";
  import { Edit3 } from "@lucide/svelte";
  import { Trash2 } from "@lucide/svelte";

  let {
    expanded,
    modelCount,
    onAddModel,
    onDelete,
    onEdit,
    onToggle,
    provider,
    saving,
  }: {
    expanded: boolean;
    modelCount: number;
    onAddModel: () => void;
    onDelete: () => void;
    onEdit: () => void;
    onToggle: () => void;
    provider: ProviderSettings;
    saving: boolean;
  } = $props();

  let providerName = $derived(provider.name || provider.baseUrl);
</script>

<div class="model-provider-row">
  <button
    type="button"
    class="model-provider-open"
    aria-expanded={expanded}
    aria-label={`${expanded ? "Collapse" : "Expand"} ${providerName}, ${modelCount} ${modelCount === 1 ? "model" : "models"}`}
    title={provider.baseUrl}
    onclick={onToggle}
  >
    <ChevronRight
      class={`model-provider-chevron ${expanded ? "is-expanded" : ""}`}
      size={13}
      aria-hidden="true"
    ></ChevronRight>

    <span class="model-provider-name">{providerName}</span>

    <span class="model-provider-count">{modelCount}</span>
  </button>

  <button
    type="button"
    class="model-provider-action"
    disabled={saving}
    title="Add model"
    aria-label={`Add model to ${providerName}`}
    onclick={onAddModel}
  >
    <Plus size={14} aria-hidden="true"></Plus>
  </button>

  <button
    type="button"
    class="model-provider-action"
    disabled={saving}
    title="Edit provider"
    aria-label={`Edit ${providerName}`}
    onclick={onEdit}
  >
    <Edit3 size={14} aria-hidden="true"></Edit3>
  </button>

  <button
    type="button"
    class="model-provider-action model-provider-delete"
    disabled={saving}
    title="Delete provider"
    aria-label={`Delete ${providerName}`}
    onclick={onDelete}
  >
    <Trash2 size={14} aria-hidden="true"></Trash2>
  </button>
</div>
