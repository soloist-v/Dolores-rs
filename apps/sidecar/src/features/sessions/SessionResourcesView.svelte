<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import type { SessionResourceSettings } from "../../api/contracts/settings";
  import type { SessionResourceKind } from "../../api/contracts/sessions";
  import { errorMessage } from "../../lib/format";
  import type { SessionRuleEffect } from "../../api/contracts/sessions";
  import { LoaderCircle } from "@lucide/svelte";
  import SessionResourceRuleSection from "../settings/SessionResourceRuleSection.svelte";
  import SessionResourceRuleDialog from "../settings/SessionResourceRuleDialog.svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import ToolRuntimePanel from "./ToolRuntimePanel.svelte";
  import { api } from "../../api/operations";

  let {
    refreshKey,
    session,
  }: {
    refreshKey: number;
    session: SessionSummary;
  } = $props();

  let settings = $state<SessionResourceSettings | null>(null);
  const setSettings = (update: StateUpdate<typeof settings>) => {
    settings = applyStateUpdate(settings, update);
  };

  let loading = $state(true);
  const setLoading = (update: StateUpdate<typeof loading>) => {
    loading = applyStateUpdate(loading, update);
  };

  let savingKey = $state<string | null>(null);
  const setSavingKey = (update: StateUpdate<typeof savingKey>) => {
    savingKey = applyStateUpdate(savingKey, update);
  };

  let localError = $state<string | null>(null);
  const setLocalError = (update: StateUpdate<typeof localError>) => {
    localError = applyStateUpdate(localError, update);
  };

  let ruleEditorKind = $state<SessionResourceKind | null>(null);
  const setRuleEditorKind = (update: StateUpdate<typeof ruleEditorKind>) => {
    ruleEditorKind = applyStateUpdate(ruleEditorKind, update);
  };

  watch(
    () => [refreshKey, session.id],
    () => {
      let disposed = false;
      setLoading(true);
      setLocalError(null);
      api
        .getSessionResourceSettings({
          request: { sessionId: session.id },
        })
        .then((value) => {
          if (!disposed) setSettings(value);
        })
        .catch((caught) => {
          if (!disposed) setLocalError(errorMessage(caught));
        })
        .finally(() => {
          if (!disposed) setLoading(false);
        });
      return () => {
        disposed = true;
      };
    },
  );

  async function saveRule(
    kind: SessionResourceKind,
    targetId: string,
    effect: SessionRuleEffect,
  ): Promise<boolean> {
    setSavingKey(`${kind}:${targetId}`);
    setLocalError(null);
    try {
      setSettings(
        await api.saveSessionResourceRule({
          request: {
            sessionId: session.id,
            resourceKind: kind,
            targetId,
            effect,
          },
        }),
      );
      return true;
    } catch (caught) {
      setLocalError(errorMessage(caught));
      return false;
    } finally {
      setSavingKey(null);
    }
  }

  async function deleteRule(kind: SessionResourceKind, targetId: string) {
    setSavingKey(`${kind}:${targetId}`);
    setLocalError(null);
    try {
      setSettings(
        await api.deleteSessionResourceRule({
          request: {
            sessionId: session.id,
            resourceKind: kind,
            targetId,
          },
        }),
      );
    } catch (caught) {
      setLocalError(errorMessage(caught));
    } finally {
      setSavingKey(null);
    }
  }
</script>

<section class="relative flex min-h-0 flex-1 flex-col overflow-hidden">
  <div class="min-h-0 flex-1 overflow-y-auto px-3 py-3">
    <div class="space-y-4">
      <ToolRuntimePanel sessionId={session.id} />
      {#if loading}<div class="flex items-center gap-2 text-xs text-zinc-500">
          <LoaderCircle size={14} class="animate-spin" aria-hidden="true"
          ></LoaderCircle>
          Loading session resources...
        </div>{:else}{#if settings}<SessionResourceRuleSection
            items={settings.mcpServers}
            kind="mcp_server"
            label="MCP servers"
            rules={settings.mcpRules}
            {savingKey}
            onAdd={() => {
              setLocalError(null);
              setRuleEditorKind("mcp_server");
            }}
            onDelete={(targetId) => void deleteRule("mcp_server", targetId)}
          ></SessionResourceRuleSection>{/if}{/if}

      {#if localError}<div
          class="rounded border border-rose-500/35 bg-rose-500/10 px-3 py-2 text-xs leading-5 text-rose-200"
        >
          {localError}
        </div>{/if}

      <div
        class="session-resource-notice rounded border px-3 py-2 text-[11px] leading-5"
      >
        Exclude rules override includes. Changes apply the next time this
        session runtime starts; global disabled state and agent permissions
        still take priority.
      </div>
    </div>
  </div>

  {#if ruleEditorKind && settings}{#key ruleEditorKind}<SessionResourceRuleDialog
        error={localError}
        items={settings.mcpServers}
        kind={ruleEditorKind}
        rules={settings.mcpRules}
        saving={savingKey != null}
        onCancel={() => {
          setLocalError(null);
          setRuleEditorKind(null);
        }}
        onSave={async (targetId, effect) => {
          const saved = await saveRule(ruleEditorKind!, targetId, effect);
          if (saved) setRuleEditorKind(null);
        }}
      ></SessionResourceRuleDialog>{/key}{/if}
</section>
