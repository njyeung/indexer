<script lang="ts">
  import { toasts } from "../lib/toasts.svelte";
  import Icon from "./Icon.svelte";
</script>

<div class="toasts" aria-live="polite">
  {#each toasts.items as t (t.id)}
    <div class="toast" class:error={t.error} role={t.error ? "alert" : "status"}>
      <span>{t.text}</span>
      <button title="Dismiss" onclick={() => toasts.dismiss(t.id)}><Icon name="close" size={14} /></button>
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    left: 50%;
    bottom: 1.25rem;
    z-index: 50;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.5rem;
    transform: translateX(-50%);
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    max-width: min(90vw, 36rem);
    padding: 0.5rem 0.6rem 0.5rem 0.9rem;
    border-radius: 8px;
    background: #23252a;
    color: #f2f3f5;
    font-size: 0.9rem;
    box-shadow: 0 4px 18px rgba(0, 0, 0, 0.3);
    pointer-events: auto;
  }
  .toast.error {
    background: #8f2d2d;
  }
  button {
    display: grid;
    place-items: center;
    padding: 0.15rem;
    border: 0;
    border-radius: 4px;
    background: none;
    color: inherit;
    opacity: 0.75;
    cursor: pointer;
  }
  button:hover {
    opacity: 1;
  }
</style>
