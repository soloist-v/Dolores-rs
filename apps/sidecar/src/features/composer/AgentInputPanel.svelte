<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { AgentInputRequest } from "../../api/contracts/sessions";
  import { X } from "@lucide/svelte";
  import { LoaderCircle } from "@lucide/svelte";
  import { Check } from "@lucide/svelte";

  let {
    request,
    resolving,
    onAnswer,
    onCancel,
  }: {
    request: AgentInputRequest;
    resolving: boolean;
    onAnswer: (answer: Record<string, string>) => void;
    onCancel: () => void;
  } = $props();

  let selected = $state<Record<string, string>>({});
  const setSelected = (update: StateUpdate<typeof selected>) => {
    selected = applyStateUpdate(selected, update);
  };

  let custom = $state<Record<string, string>>({});
  const setCustom = (update: StateUpdate<typeof custom>) => {
    custom = applyStateUpdate(custom, update);
  };

  let answers = $derived(
    Object.fromEntries(
      request.questions.flatMap((question) => {
        const freeForm = custom[question.id]?.trim();
        const value = freeForm || selected[question.id];
        return value ? [[question.id, value]] : [];
      }),
    ),
  );

  let complete = $derived(
    Object.keys(answers).length === request.questions.length,
  );
</script>

<form
  class="rounded-md border border-sky-500/40 bg-zinc-900 p-3 shadow-sm"
  onsubmit={(event) => {
    event.preventDefault();
    if (complete && !resolving) {
      onAnswer(answers);
    }
  }}
>
  <div class="space-y-3">
    {#each request.questions as question (question.id)}<fieldset
        disabled={resolving}
      >
        <legend class="mb-1 text-xs font-medium text-zinc-300"
          >{question.header}</legend
        >

        <p class="mb-2 text-sm text-zinc-100">{question.question}</p>

        <div class="space-y-1.5">
          {#each question.options as option (option.label)}<label
              class="flex cursor-pointer items-start gap-2 rounded px-1 py-1 hover:bg-zinc-800"
            >
              <input
                type="radio"
                name={`${request.id}:${question.id}`}
                class="mt-1 accent-sky-500"
                checked={selected[question.id] === option.label &&
                  !custom[question.id]?.trim()}
                onchange={() => {
                  setSelected((current) => ({
                    ...current,
                    [question.id]: option.label,
                  }));
                  setCustom((current) => ({ ...current, [question.id]: "" }));
                }}
              />

              <span class="min-w-0">
                <span class="block text-xs text-zinc-200">{option.label}</span>

                <span class="block text-[11px] leading-4 text-zinc-500"
                  >{option.description}</span
                >
              </span>
            </label>{/each}

          <input
            type="text"
            value={custom[question.id] ?? ""}
            maxLength={2000}
            class="mt-1 w-full rounded border border-zinc-700 bg-zinc-950 px-2 py-1.5 text-xs outline-none focus:border-sky-500"
            placeholder="Other response"
            oninput={(event) =>
              setCustom((current) => ({
                ...current,
                [question.id]: event.currentTarget.value,
              }))}
          />
        </div>
      </fieldset>{/each}
  </div>

  <div class="mt-3 flex justify-end gap-2">
    <button
      type="button"
      class="grid size-7 place-items-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100 disabled:opacity-50"
      title="Cancel request"
      aria-label="Cancel request"
      disabled={resolving}
      onclick={onCancel}
    >
      <X size={15}></X>
    </button>

    <button
      type="submit"
      class="inline-flex h-7 items-center gap-1 rounded bg-sky-500 px-2.5 text-xs font-medium text-white hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-50"
      disabled={!complete || resolving}
    >
      {#if resolving}<LoaderCircle size={13} class="animate-spin"
        ></LoaderCircle>{:else}<Check size={13}></Check>{/if}
      Submit</button
    >
  </div>
</form>
