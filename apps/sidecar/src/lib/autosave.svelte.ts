import { watch } from "./reactivity.svelte";
export function createAutoSavingSettings<T>(
  savedValue: () => T,
  save: (value: T) => Promise<void>,
  debounceMs: number,
) {
  let draft = $state(savedValue());
  let confirmed = savedValue();
  let queued: T | undefined;
  let inFlight = false;
  async function drain() {
    if (inFlight) return;
    inFlight = true;
    try {
      while (queued !== undefined) {
        const value = queued;
        queued = undefined;
        await save(value);
      }
    } finally {
      inFlight = false;
    }
  }
  watch(
    () => JSON.stringify(savedValue()),
    () => {
      const previous = confirmed;
      confirmed = savedValue();
      if (JSON.stringify(draft) === JSON.stringify(previous)) draft = confirmed;
    },
  );
  watch(
    () => JSON.stringify(draft),
    () => {
      if (JSON.stringify(draft) === JSON.stringify(confirmed)) return;
      const timeout = window.setTimeout(() => {
        queued = $state.snapshot(draft) as T;
        void drain();
      }, debounceMs);
      return () => clearTimeout(timeout);
    },
  );
  return {
    get value() {
      return draft;
    },
    set(update: T | ((current: T) => T)) {
      draft =
        typeof update === "function"
          ? (update as (current: T) => T)(draft)
          : update;
    },
  };
}
