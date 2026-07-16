# Dolores Desktop Sidecar Plan

## Goal

Turn Dolores Desktop from a large standalone chat window into a small always-available Agent sidecar that can sit beside any host application: VS Code, Zed, Unreal Engine, PyCharm, browsers, terminals, or design tools.

The target shape is closer to a plugin panel than a full desktop app:

- narrow vertical window docked near the right side of the screen
- always on top by default
- compact toolbar for common actions
- collapsible into a small translucent status bubble
- optimized for Agent conversation, tool progress, and future artifact previews

This lets Dolores behave like an Agent layer over any application instead of competing with the user's main workspace.

## Product Model

### Sidecar Mode

Sidecar mode is the primary UI.

Recommended defaults:

- Width: 380-460 logical pixels.
- Height: 80-95% of the current monitor work area.
- Position: snapped to the right edge by default.
- Window: always on top, lightweight frame, no heavy app chrome.
- Layout: vertical, chat-first, with composer pinned at the bottom.

The sidecar should feel like a compact assistant panel:

- the host application remains the user's real workspace
- Dolores remains visible but does not dominate the screen
- conversation and tool progress remain readable
- project and session controls are one click away

### Bubble Mode

Bubble mode is the collapsed form.

Recommended behavior:

- small draggable translucent bubble or capsule
- always on top
- shows only high-value state: idle, running, stopped, error, waiting for user
- click expands back to sidecar mode
- right-click or long press opens quick actions
- automatically used when Dolores starts `computer_use`, so the Agent does not block its own target UI

The first implementation can be a small rectangular/rounded window. A true circular translucent bubble and click-through behavior can come later.

### Preview Mode

Preview mode is the future Agent artifact surface.

It should eventually show:

- changed files
- diffs
- generated images or screenshots
- web previews
- subagent run logs
- terminal excerpts
- task summaries and final deliverables

This should not take over the main sidecar initially. Start with task-completion artifacts and add richer previews as the workflow stabilizes.

## Core Layout

### Header Toolbar

The sidecar header should be dense and utility-focused.

Suggested controls:

- Collapse/expand
- Back to session list
- Open project/workspace
- Open current session workspace directory
- Restart session runtime
- Stop current task
- Settings

The title can be minimal. Avoid using large branding in the sidecar; the window should feel like a tool panel.

### Main Body

The body switches between:

- session list
- active chat timeline
- settings
- subagent log modal
- artifact preview panel

The default home view should be the session list. A sidecar is an always-available
workspace companion, so the first interaction should be reopening recent work or
starting a new task, not a welcome screen or bridge test page.

For the chat timeline:

- keep current tool folding behavior
- keep paginated timeline work
- make text density comfortable for narrow width
- prefer concise tool cards
- keep final answers easy to copy

### Composer

The composer stays pinned at the bottom.

It should support:

- text input
- attachments
- model selector
- send/stop
- optional mode toggles later, such as ask/edit/agent

The composer should remain compact. Multi-line expansion is useful, but it should not consume the whole sidecar.

## Window State Model

Desktop settings should eventually distinguish these states:

- sidecar bounds
- bubble bounds
- current display mode: `sidecar` or `bubble`
- always-on-top enabled
- snapped edge, if any
- opacity, if configurable

Suggested config shape:

```json
{
  "window": {
    "mode": "sidecar",
    "sidecar": {
      "width": 420,
      "height": 920,
      "x": 1490,
      "y": 60,
      "snapped_edge": "right"
    },
    "bubble": {
      "x": 1780,
      "y": 520
    },
    "always_on_top": true
  }
}
```

Keep backward compatibility with the current `width/height/x/y/maximized` fields during migration, then write the new structure after the next save.

## Technical Stack

Build the new sidecar as a separate app under `apps/sidecar`.

Recommended stack:

- Tauri 2 for the desktop shell and window control.
- React for the web UI framework.
- TypeScript for frontend correctness and maintainability.
- Vite for build tooling.
- Tailwind CSS for styling.
- Radix UI or shadcn-style primitives for accessible dialogs, menus, popovers, tooltips, and controls.
- TanStack Virtual for long chat timelines and tool-call lists.
- Zustand for local UI state.
- TanStack Query or a small event store for runtime data and Tauri event synchronization.
- `react-markdown` plus `rehype` plugins for assistant messages.
- Monaco or CodeMirror for future diff/code previews.

React is the preferred web UI framework for this app because Dolores Sidecar will need mature ecosystem support for:

- virtualized long timelines
- Markdown and code rendering
- diff viewers
- command palettes
- accessible menus and dialogs
- drag and drop
- keyboard shortcuts
- artifact previews

Vue and Svelte are both viable, but React has the strongest ecosystem for complex tool-style UIs and gives the safest path for long-term sidecar development.

### App Structure

Suggested structure:

```text
apps/sidecar
  package.json
  index.html
  src/
    main.tsx
    app/
      SidecarApp.tsx
      routes.ts
      store.ts
    components/
      shell/
      toolbar/
      timeline/
      composer/
      sessions/
      artifacts/
      settings/
    lib/
      tauri.ts
      events.ts
      models.ts
  src-tauri/
    Cargo.toml
    tauri.conf.json
    src/
      main.rs
      commands.rs
      window.rs
      runtime.rs
```

The Tauri backend should stay thin:

- call `dolores-core`
- own window operations
- expose Tauri commands
- emit runtime/session/timeline events
- avoid duplicating business logic from `dolores-core`

The React frontend should own:

- view state
- sidecar and bubble presentation
- timeline rendering
- composer UX
- settings forms
- artifact previews

## Runtime Behavior

### Always On Top

Always-on-top should be enabled by default for the sidecar and bubble.

It should be configurable because some users may prefer normal window stacking.

### Auto Collapse During Computer Use

When `computer_use` starts:

- switch to bubble mode automatically
- show running status in the bubble
- allow the user to expand manually if needed
- do not steal focus from the target application unless the user expands Dolores

When `computer_use` completes:

- remain in bubble mode if the user had manually collapsed before
- otherwise restore sidecar mode

This requires tracking whether collapse was automatic or user-requested.

### Stop Control

The bubble should expose a fast stop control, either:

- small stop button on hover
- right-click menu item
- global hotkey remains the primary emergency stop

### Session Navigation

The sidecar should support quick movement between:

- current chat
- session list
- current workspace directory
- project open dialog

The back button should return to the session list from active chat and return from nested views to the active chat.

## Implementation Plan

Current status:

- Phase 1 scaffold has been implemented in `apps/sidecar`.
- The sidecar uses Tauri 2, React, TypeScript, Vite, Tailwind CSS, and a minimal Rust command bridge.
- The existing Dioxus desktop app remains intact.

### Phase 1: Scaffold `apps/sidecar`

- Add a new Tauri 2 + React + TypeScript + Vite app under `apps/sidecar`.
- Add Tailwind CSS.
- Add basic Radix/shadcn-style UI primitives.
- Add a minimal Tauri command to verify Rust-to-React communication.
- Keep the existing Dioxus desktop app intact during this phase.

Verification:

- `npm install` or chosen package manager install works.
- Tauri dev server launches.
- React UI can call a Rust command.
- Release build can package the sidecar shell.

### Phase 2: Sidecar Defaults

- Change default desktop window size to a narrow sidecar shape.
- Add always-on-top option and default it to true.
- Reduce large-app chrome and make the current layout fit narrow width.
- Add compact top toolbar with collapse placeholder, session list/back, open project, open workspace, settings.

Verification:

- Launch at default size on common 1080p and 1440p displays.
- Ensure chat, composer, and settings remain usable at 380-460px width.

### Phase 3: Sidecar Navigation

- Make session list and active chat explicit top-level views.
- Use session list as the default home view.
- Add back button behavior.
- Add open current workspace directory action.
- Keep existing session runtime behavior unchanged.

Verification:

- Create/open session.
- Return to session list.
- Reopen session.
- Open workspace directory.

### Phase 4: Bubble Mode

- Add `DesktopWindowMode::{Sidecar, Bubble}` state.
- Collapse action switches to bubble mode.
- Bubble starts as a small always-on-top utility window.
- Clicking bubble restores sidecar.
- Store separate sidecar and bubble bounds.

Verification:

- Collapse and expand repeatedly.
- Move bubble and restart app.
- Confirm sidecar bounds are not overwritten by bubble bounds.

### Phase 5: Computer Use Auto Collapse

- Emit or observe runtime/tool state for `computer_use`.
- Auto-collapse sidecar while `computer_use` is active.
- Preserve user intent: distinguish user-collapsed from auto-collapsed.
- Show running state in bubble.

Verification:

- Start a computer-use task.
- Confirm Dolores collapses before interaction.
- Confirm stop hotkey still works.
- Confirm Dolores returns only when appropriate.

### Phase 6: Polish

- Add edge snapping.
- Add configurable opacity for bubble.
- Add hover actions.
- Add optional click-through for bubble when idle.
- Improve animation only after behavior is reliable.

Verification:

- Multi-monitor movement.
- DPI scaling.
- Windows taskbar positions.
- Restore after app restart.

### Phase 7: Artifact Preview

- Add task completion artifact summary.
- Show changed files and generated files.
- Add diff preview panel or modal.
- Add subagent log viewer in a detached modal/panel.

Verification:

- Complete file-editing task.
- Inspect changed files.
- Open diff preview.
- Copy final answer.

## Design Constraints

- The sidecar must not feel like a landing page.
- The first screen should be usable: session list or active chat.
- Avoid oversized hero text, large empty branding, or decorative panels.
- Keep controls icon-first with tooltips where possible.
- Keep cards small and functional.
- Avoid nested cards.
- Keep text readable at narrow width.

## Open Questions

- Should the sidecar be frameless, or keep the native title bar at first for reliability?
- Should always-on-top be default-on for all users or only after the sidecar layout lands?
- Should bubble be a separate window or the same window resized and restyled?
- Should click-through be supported, or is drag/expand enough?
- How should bubble state show errors without becoming noisy?
- Should artifact preview be inside the sidecar, a modal, or a second optional panel?
- Which package manager should `apps/sidecar` standardize on: npm, pnpm, or bun?

## Recommended First Cut

Do not start with a perfect translucent bubble. Start with a reliable Tauri + React sidecar:

1. Scaffold `apps/sidecar`.
2. Narrow default sidecar window.
3. Always-on-top setting.
4. Compact toolbar.
5. Session list/back navigation.
6. Collapse into a small rectangular bubble.

Once that feels stable, refine the visual polish.
