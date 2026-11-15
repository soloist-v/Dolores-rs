<script lang="ts">
  import { isDesktop } from "../../platform/desktop";
  import { applyStateUpdate, type StateUpdate } from "../../lib/stateUpdate";
  import type { WindowPoint } from "../../platform/contracts";
  import type { AppTheme } from "../../app/theme";
  import { appWindow } from "../../platform/windows";
  import appIcon from "../../assets/icon.png";
  import { Home } from "@lucide/svelte";
  import { Shirt } from "@lucide/svelte";
  import ThemeMenuItem from "./ThemeMenuItem.svelte";
  import { Sun } from "@lucide/svelte";
  import { Moon } from "@lucide/svelte";
  import { Sparkles } from "@lucide/svelte";
  import { Settings } from "@lucide/svelte";
  import ServerAddressButton from "./ServerAddressButton.svelte";
  import WindowButton from "./WindowButton.svelte";
  import { Minus } from "@lucide/svelte";
  import { Square } from "@lucide/svelte";
  import { X } from "@lucide/svelte";
  import { watch } from "../../lib/reactivity.svelte";
  import { Bot } from "@lucide/svelte";

  let {
    enterBubbleMode,
    goHome,
    isHome,
    openSettings,
    sessionWindow,
    setTheme,
    theme,
    openAgents,
    activeAgentCount,
    agentsOpen,
  }: {
    enterBubbleMode: (anchor?: WindowPoint) => void;
    goHome: () => void;
    isHome: boolean;
    openSettings: () => void;
    sessionWindow: boolean;
    setTheme: (theme: AppTheme) => void;
    theme: AppTheme;
    openAgents: () => void;
    activeAgentCount: number;
    agentsOpen: boolean;
  } = $props();

  let themeMenuOpen = $state(false);
  const setThemeMenuOpen = (update: StateUpdate<typeof themeMenuOpen>) => {
    themeMenuOpen = applyStateUpdate(themeMenuOpen, update);
  };

  let themeMenuRef: { current: HTMLDivElement | null } = { current: null };

  watch(
    () => [themeMenuOpen],
    () => {
      if (!themeMenuOpen) {
        return;
      }
      function closeThemeMenu(event: MouseEvent) {
        if (!themeMenuRef.current?.contains(event.target as Node)) {
          setThemeMenuOpen(false);
        }
      }
      function closeThemeMenuOnEscape(event: globalThis.KeyboardEvent) {
        if (event.key === "Escape") {
          setThemeMenuOpen(false);
        }
      }
      window.addEventListener("mousedown", closeThemeMenu);
      window.addEventListener("keydown", closeThemeMenuOnEscape);
      return () => {
        window.removeEventListener("mousedown", closeThemeMenu);
        window.removeEventListener("keydown", closeThemeMenuOnEscape);
      };
    },
  );
</script>

<div
  role="presentation"
  class="sidecar-titlebar grid h-8 shrink-0 grid-cols-[auto_1fr_auto] items-center border-b border-zinc-800 bg-zinc-950 text-zinc-300"
  ondblclick={() => void appWindow.toggleMaximize()}
  onmousedown={(event) => {
    if (event.button === 0 && event.detail === 1) {
      void appWindow.startDragging();
    }
  }}
>
  <div class="flex items-center gap-2 pl-2">
    <img
      class="size-4 rounded-sm"
      src={appIcon}
      alt=""
      draggable={false}
      aria-hidden="true"
    />
  </div>

  <div></div>

  <div class="flex h-full justify-end">
    <ServerAddressButton />
    <button
      type="button"
      class="relative grid h-full w-9 place-items-center hover:bg-zinc-800"
      aria-label="Background agents"
      aria-pressed={agentsOpen}
      title={`Background agents · ${activeAgentCount} active`}
      onmousedown={(event) => event.stopPropagation()}
      ondblclick={(event) => event.stopPropagation()}
      onclick={openAgents}
    >
      <Bot size={15} />
      {#if activeAgentCount > 0}<span
          class="absolute right-0 top-0 rounded-full bg-emerald-600 px-1 text-[9px] text-white"
          aria-label={`${activeAgentCount} active agents`}
          >{activeAgentCount}</span
        >{/if}
    </button>
    {#if !sessionWindow && !isHome}<button
        type="button"
        class="grid h-full w-9 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
        title="Home"
        aria-label="Home"
        onmousedown={(event) => event.stopPropagation()}
        ondblclick={(event) => event.stopPropagation()}
        onclick={goHome}
      >
        <Home size={14} aria-hidden="true"></Home>
      </button>{/if}

    <div bind:this={themeMenuRef.current} class="relative h-full">
      <button
        type="button"
        class="grid h-full w-9 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
        title="Choose theme"
        aria-label="Choose theme"
        aria-haspopup="menu"
        aria-expanded={themeMenuOpen}
        onmousedown={(event) => event.stopPropagation()}
        ondblclick={(event) => event.stopPropagation()}
        onclick={() => setThemeMenuOpen((current) => !current)}
      >
        <Shirt size={14} aria-hidden="true"></Shirt>
      </button>

      {#if themeMenuOpen}<div
          class="absolute right-0 top-full z-50 w-36 overflow-hidden rounded-b border border-zinc-700 bg-zinc-950 py-1 shadow-xl"
          role="menu"
          tabindex="-1"
          aria-label="Theme"
          onmousedown={(event) => event.stopPropagation()}
          ondblclick={(event) => event.stopPropagation()}
        >
          <ThemeMenuItem
            active={theme === "light"}
            label="Light"
            onSelect={() => {
              setTheme("light");
              setThemeMenuOpen(false);
            }}
            >{#snippet icon()}<Sun size={14} aria-hidden="true"
              ></Sun>{/snippet}</ThemeMenuItem
          >

          <ThemeMenuItem
            active={theme === "dark"}
            label="Dark"
            onSelect={() => {
              setTheme("dark");
              setThemeMenuOpen(false);
            }}
            >{#snippet icon()}<Moon size={14} aria-hidden="true"
              ></Moon>{/snippet}</ThemeMenuItem
          >

          <ThemeMenuItem
            active={theme === "glass"}
            label="Dark Glass"
            onSelect={() => {
              setTheme("glass");
              setThemeMenuOpen(false);
            }}
            >{#snippet icon()}<Sparkles size={14} aria-hidden="true"
              ></Sparkles>{/snippet}</ThemeMenuItem
          >

          <ThemeMenuItem
            active={theme === "light-glass"}
            label="Light Glass"
            onSelect={() => {
              setTheme("light-glass");
              setThemeMenuOpen(false);
            }}
            >{#snippet icon()}<Sparkles size={14} aria-hidden="true"
              ></Sparkles>{/snippet}</ThemeMenuItem
          >
        </div>{/if}
    </div>

    {#if !sessionWindow}<button
        type="button"
        class="grid h-full w-9 place-items-center text-sm text-zinc-300 hover:bg-zinc-800 hover:text-white"
        title="Settings"
        aria-label="Settings"
        onmousedown={(event) => event.stopPropagation()}
        ondblclick={(event) => event.stopPropagation()}
        onclick={openSettings}
      >
        <Settings size={14} aria-hidden="true"></Settings>
      </button>{/if}

    {#if isDesktop && !sessionWindow}<WindowButton
        label="Collapse to bubble"
        onClick={(event) => {
          const rect = event.currentTarget.getBoundingClientRect();
          enterBubbleMode({
            x: rect.left + rect.width / 2,
            y: rect.top + rect.height / 2,
          });
        }}
      >
        <Minus size={14} aria-hidden="true"></Minus>
      </WindowButton>{/if}

    {#if isDesktop}
      <WindowButton
        label="Maximize"
        onClick={() => void appWindow.toggleMaximize()}
      >
        <Square size={13} aria-hidden="true"></Square>
      </WindowButton>

      <WindowButton label="Close" danger onClick={() => void appWindow.close()}>
        <X size={15} aria-hidden="true"></X>
      </WindowButton>{/if}
  </div>
</div>
