<script lang="ts">
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { SettingsTab } from "../../api/contracts/settings";
  import { SETTINGS_TABS } from "./utils";
  import { visibleSettingsTabCount } from "../../app/settingsTabLayout";
  import { Settings } from "@lucide/svelte";
  import { ChevronDown } from "@lucide/svelte";
  import { Check } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { elementRef } from "../../lib/dom";
  import { onMount } from "svelte";

  let {
    activeTab,
    onChange,
  }: {
    activeTab: SettingsTab;
    onChange: (tab: SettingsTab) => void;
  } = $props();

  let moreOpen = $state(false);
  const setMoreOpen = (update: StateUpdate<typeof moreOpen>) => {
    moreOpen = applyStateUpdate(moreOpen, update);
  };

  let visibleCount = $state(SETTINGS_TABS.length);
  const setVisibleCount = (update: StateUpdate<typeof visibleCount>) => {
    visibleCount = applyStateUpdate(visibleCount, update);
  };

  let tabsRef: { current: HTMLElement | null } = { current: null };

  let moreRef: { current: HTMLDivElement | null } = { current: null };

  let measureListRef: { current: HTMLDivElement | null } = { current: null };

  let tabMeasureRefs: { current: Array<HTMLSpanElement | null> } = {
    current: [],
  };

  let moreMeasureRef: { current: HTMLSpanElement | null } = { current: null };

  let visibleTabs = $derived(SETTINGS_TABS.slice(0, visibleCount));

  let overflowTabs = $derived(SETTINGS_TABS.slice(visibleCount));

  let activeTabOverflowed = $derived(
    overflowTabs.some((tab) => tab.id === activeTab),
  );

  onMount(() => {
    const tabs = tabsRef.current;
    const measureList = measureListRef.current;
    if (!tabs || !measureList) {
      return;
    }
    const tabsElement = tabs;
    const measureListElement = measureList;
    function updateOverflow() {
      const tabWidths = SETTINGS_TABS.map(
        (_tab, index) =>
          tabMeasureRefs.current[index]?.getBoundingClientRect().width ?? 0,
      );
      const moreWidth =
        moreMeasureRef.current?.getBoundingClientRect().width ?? 0;
      const styles = window.getComputedStyle(measureListElement);
      const gap = Number.parseFloat(styles.columnGap || styles.gap) || 0;
      const nextVisibleCount = visibleSettingsTabCount(
        tabWidths,
        moreWidth,
        tabsElement.clientWidth,
        gap,
      );
      setVisibleCount((current) =>
        current === nextVisibleCount ? current : nextVisibleCount,
      );
      if (nextVisibleCount === SETTINGS_TABS.length) {
        setMoreOpen(false);
      }
    }
    updateOverflow();
    const observer = new ResizeObserver(updateOverflow);
    observer.observe(tabsElement);
    return () => observer.disconnect();
  });

  watch(
    () => [moreOpen],
    () => {
      if (!moreOpen) {
        return;
      }
      function closeMore(event: MouseEvent) {
        if (!moreRef.current?.contains(event.target as Node)) {
          setMoreOpen(false);
        }
      }
      function closeMoreOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape") {
          setMoreOpen(false);
        }
      }
      window.addEventListener("mousedown", closeMore);
      window.addEventListener("keydown", closeMoreOnEscape);
      return () => {
        window.removeEventListener("mousedown", closeMore);
        window.removeEventListener("keydown", closeMoreOnEscape);
      };
    },
  );

  function selectTab(tab: SettingsTab) {
    onChange(tab);
    setMoreOpen(false);
  }
</script>

<nav
  bind:this={tabsRef.current}
  class="settings-tabs"
  aria-label="Settings sections"
>
  <div class="settings-tab-list" role="tablist">
    {#each visibleTabs as tab (tab.id)}<button
        id={`settings-tab-${tab.id}`}
        type="button"
        role="tab"
        class={`settings-tab ${activeTab === tab.id ? "settings-tab-active" : ""}`}
        aria-controls={`settings-panel-${tab.id}`}
        aria-selected={activeTab === tab.id}
        onclick={() => selectTab(tab.id)}
      >
        {tab.label}
      </button>{/each}

    {#if overflowTabs.length > 0}<div
        bind:this={moreRef.current}
        class="settings-more"
      >
        <button
          type="button"
          class={`settings-tab settings-more-trigger ${activeTabOverflowed ? "settings-tab-active" : ""}`}
          aria-expanded={moreOpen}
          aria-haspopup="menu"
          onclick={() => setMoreOpen((open) => !open)}
        >
          <span>More</span>

          <ChevronDown size={12} aria-hidden="true"></ChevronDown>
        </button>

        {#if moreOpen}<div class="settings-more-menu" role="menu" tabindex="-1">
            {#each overflowTabs as tab (tab.id)}<button
                type="button"
                class="settings-more-item"
                role="menuitemradio"
                aria-checked={activeTab === tab.id}
                aria-controls={`settings-panel-${tab.id}`}
                onclick={() => selectTab(tab.id)}
              >
                <span>{tab.label}</span>

                {#if activeTab === tab.id}<Check size={13} aria-hidden="true"
                  ></Check>{/if}
              </button>{/each}
          </div>{/if}
      </div>{/if}

    <div
      bind:this={measureListRef.current}
      class="settings-tab-measurements"
      aria-hidden="true"
    >
      {#each SETTINGS_TABS as tab, index (tab.id)}<span
          use:elementRef={(element) => {
            tabMeasureRefs.current[index] = element;
          }}
          class="settings-tab settings-tab-measure"
        >
          {tab.label}
        </span>{/each}

      <span
        bind:this={moreMeasureRef.current}
        class="settings-tab settings-tab-measure"
      >
        <span>More</span>

        <ChevronDown size={12} aria-hidden="true"></ChevronDown>
      </span>
    </div>
  </div>
</nav>
