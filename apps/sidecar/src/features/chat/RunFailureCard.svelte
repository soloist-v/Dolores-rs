<script lang="ts">
  import { CircleAlert } from "@lucide/svelte";

  let { message }: { message: string } = $props();
</script>

<article class="timeline-message timeline-run-failure-message" role="alert">
  <div class="timeline-run-failure-card">
    <div class="timeline-run-failure-header">
      <CircleAlert size={15} strokeWidth={2.1} aria-hidden="true"></CircleAlert>

      <span>Response failed</span>
    </div>

    <p class="timeline-run-failure-detail">{message}</p>
  </div>
</article>
