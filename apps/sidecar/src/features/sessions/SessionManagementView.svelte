<script lang="ts">
  import type { SessionManagementTab } from "../../api/contracts/sessions";
  import type { ChildSessionSummary } from "../../api/contracts/sessions";
  import type { SessionSummary } from "../../api/contracts/sessions";
  import SessionResourcesView from "./SessionResourcesView.svelte";
  import ChildSessionListView from "./ChildSessionListView.svelte";

  let {
    activeTab,
    childSessionOffset,
    onChildSessionOffsetChange,
    onTabChange,
    openChild,
    refreshKey,
    session,
  }: {
    activeTab: SessionManagementTab;
    childSessionOffset: number;
    onChildSessionOffsetChange: (offset: number) => void;
    onTabChange: (tab: SessionManagementTab) => void;
    openChild: (child: ChildSessionSummary) => void;
    refreshKey: number;
    session: SessionSummary;
  } = $props();
</script>

<section class="flex min-h-0 flex-1 flex-col overflow-hidden">
  <div
    class="session-resource-tabs flex shrink-0 gap-1 overflow-x-auto border-b px-3 pt-2"
    role="tablist"
    aria-label="Session management sections"
  >
    <button
      type="button"
      role="tab"
      aria-selected={activeTab === "resources"}
      class="session-resource-tab shrink-0 whitespace-nowrap rounded-t px-3 py-2 text-xs"
      onclick={() => onTabChange("resources")}>Resources</button
    >

    <button
      type="button"
      role="tab"
      aria-selected={activeTab === "childSessions"}
      class="session-resource-tab shrink-0 whitespace-nowrap rounded-t px-3 py-2 text-xs"
      onclick={() => onTabChange("childSessions")}>Child sessions</button
    >
  </div>

  {#if activeTab === "resources"}<SessionResourcesView {refreshKey} {session}
    ></SessionResourcesView>{:else}<ChildSessionListView
      offset={childSessionOffset}
      parent={session}
      {refreshKey}
      onOffsetChange={onChildSessionOffsetChange}
      {openChild}
    ></ChildSessionListView>{/if}
</section>
