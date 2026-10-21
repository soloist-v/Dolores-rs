<script lang="ts">
  import type { ModelSettings } from "../../api/contracts/settings";
  import { Star } from "@lucide/svelte";
  import { Edit3 } from "@lucide/svelte";
  import { Trash2 } from "@lucide/svelte";

  let {
    model,
    onDelete,
    onEdit,
    onSetDefault,
    saving,
  }: {
    model: ModelSettings;
    onDelete: () => void;
    onEdit: () => void;
    onSetDefault: () => void;
    saving: boolean;
  } = $props();
</script>

<div class="model-provider-model-row">
  <button
    type="button"
    class="model-provider-model-open"
    title={model.apiModel}
    onclick={onEdit}
  >
    <span class="truncate">{model.name || model.apiModel}</span>
  </button>

  <button
    type="button"
    class={`model-provider-action model-default-action ${model.isDefault ? "is-default" : ""}`}
    disabled={saving}
    title={model.isDefault ? "Default model" : "Set default"}
    aria-label={model.isDefault ? "Default model" : "Set default"}
    aria-pressed={model.isDefault}
    onclick={onSetDefault}
  >
    <Star
      size={13}
      fill={model.isDefault ? "currentColor" : "none"}
      aria-hidden="true"
    ></Star>
  </button>

  <button
    type="button"
    class="model-provider-action"
    disabled={saving}
    title="Edit model"
    aria-label={`Edit ${model.name || model.apiModel}`}
    onclick={onEdit}
  >
    <Edit3 size={13} aria-hidden="true"></Edit3>
  </button>

  <button
    type="button"
    class="model-provider-action model-provider-delete"
    disabled={saving}
    title="Delete model"
    aria-label={`Delete ${model.name || model.apiModel}`}
    onclick={onDelete}
  >
    <Trash2 size={13} aria-hidden="true"></Trash2>
  </button>
</div>
