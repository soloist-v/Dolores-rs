import { untrack } from "svelte";
/** Observe explicit dependencies; async callbacks always read the current state. */
export function watch(
  dependencies: () => unknown,
  effect: () => void | (() => void),
) {
  $effect(() => {
    dependencies();
    return untrack(effect);
  });
}
