<script lang="ts">
  import { additionalParamsFields } from "./utils";
  import { ADDITIONAL_PARAM_COMPONENTS } from "./parameterControls";
  import { getNestedValue } from "./utils";
  import { setNestedValue } from "./utils";

  let {
    schema,
    value,
    onChange,
  }: {
    schema: Record<string, unknown>;
    value: Record<string, unknown>;
    onChange: (value: Record<string, unknown>) => void;
  } = $props();

  const fields = $derived.by(() => additionalParamsFields(schema));
</script>

{#if fields.length === 0}{:else}<section class="border-t border-zinc-800 pt-3">
    <div class="text-[11px] uppercase tracking-wide text-zinc-500">
      Parameter controls
    </div>

    <div class="mt-2 space-y-3">
      {#each fields as field (field.path.join("."))}{@const Component =
          ADDITIONAL_PARAM_COMPONENTS[field.component]}
        {@const fieldValue = getNestedValue(value, field.path)}
        <div class="space-y-1">
          <div class="text-xs text-zinc-300">{field.label}</div>

          {#if field.description}<div
              class="text-[11px] leading-4 text-zinc-500"
            >
              {field.description}
            </div>{/if}

          <Component
            schema={field.schema}
            ui={field.ui}
            value={fieldValue}
            onChange={(nextValue) =>
              onChange(setNestedValue(value, field.path, nextValue))}
          ></Component>
        </div>{/each}
    </div>
  </section>{/if}
