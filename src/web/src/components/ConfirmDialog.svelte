<script lang="ts">
  import { confirmer } from "../lib/confirm.svelte";

  let dialog: HTMLDialogElement;
  const r = $derived(confirmer.request);

  // A <dialog> shown modally: it traps focus, Esc cancels, and it isn't one of the browser's own
  // blocking prompts.
  $effect(() => {
    if (r && !dialog.open) dialog.showModal();
    else if (!r && dialog.open) dialog.close();
  });
</script>

<dialog
  bind:this={dialog}
  oncancel={(e) => {
    e.preventDefault();
    confirmer.answer(false);
  }}
>
  {#if r}
    <h2>{r.title}</h2>
    <p>{r.body}</p>
    {#if r.items}
      <ul>
        {#each r.items.slice(0, 8) as name, i (i)}<li>{name}</li>{/each}
        {#if r.items.length > 8}<li class="muted">and {r.items.length - 8} more</li>{/if}
      </ul>
    {/if}
    <div class="buttons">
      <button class="btn" onclick={() => confirmer.answer(false)}>Cancel</button>
      <button class="btn danger" onclick={() => confirmer.answer(true)}>{r.action}</button>
    </div>
  {/if}
</dialog>

<style>
  dialog {
    width: min(92vw, 26rem);
    padding: 1.25rem 1.25rem 1rem;
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--bg);
    color: var(--fg);
    box-shadow: 0 10px 40px rgba(0, 0, 0, 0.35);
  }
  dialog::backdrop {
    background: rgba(0, 0, 0, 0.45);
  }
  h2 {
    margin: 0 0 0.5rem;
    font-size: 1.05rem;
    overflow-wrap: anywhere;
  }
  p {
    margin: 0 0 0.75rem;
    font-size: 0.92rem;
  }
  ul {
    margin: 0 0 0.75rem;
    padding-left: 1.1rem;
    font-size: 0.88rem;
    max-height: 12rem;
    overflow: auto;
  }
  li {
    overflow-wrap: anywhere;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
  }
  .btn {
    cursor: pointer;
    font: inherit;
    font-size: 0.9rem;
  }
  .danger {
    background: #c03a3a;
    border-color: #c03a3a;
    color: white;
  }
  .danger:hover {
    filter: brightness(1.08);
    background: #c03a3a;
  }
</style>
