<script lang="ts">
  import { view } from "../lib/view.svelte";
  import Icon from "./Icon.svelte";
</script>

<div class="toggle" role="group" aria-label="View">
  <button aria-pressed={view.mode === "grid"} title="Grid" onclick={() => view.set("grid")}>
    <Icon name="grid" size={18} />
  </button>
  <button aria-pressed={view.mode === "list"} title="List" onclick={() => view.set("list")}>
    <Icon name="list" size={18} />
  </button>
</div>

<style>
  .toggle {
    display: flex;
    flex: none;
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
  }
  button {
    display: grid;
    place-items: center;
    padding: 0.3rem 0.5rem;
    border: 0;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }
  button[aria-pressed="true"] {
    background: var(--hover);
    color: var(--fg);
  }
</style>
