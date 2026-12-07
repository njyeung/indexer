<script lang="ts">
  import { baseName } from "../lib/api";
  import { router } from "../lib/router.svelte";
  import { isSearch, searchHref, withParam } from "../lib/search";
  import Icon from "./Icon.svelte";

  // Searches `scope`, a directory: the one on show, or a file's own.
  let { scope }: { scope: string } = $props();

  // The search on show, if this page is one in `scope`; its filters are kept as the text changes.
  const current = $derived.by(() => {
    const r = router.route;
    return r.kind === "dir" && r.path === scope && isSearch(r.query) ? r.query : null;
  });

  let value = $state(router.route.kind === "dir" ? (router.route.query.get("q") ?? "") : "");
  let input: HTMLInputElement;

  // Follow the address when it changes some other way (Back, a tag link), but not while typing,
  // where the address is following the box.
  $effect(() => {
    const q = current?.get("q") ?? "";
    if (document.activeElement !== input) value = q;
  });

  let timer: ReturnType<typeof setTimeout> | undefined;

  // Shows the search for `value`. The first change adds a history entry; later ones while typing
  // replace it, so Back leaves the search rather than undoing it a letter at a time.
  function apply() {
    clearTimeout(timer);
    const params = withParam(current ?? new URLSearchParams(), "q", value.trim() ? value : "");
    router.go(searchHref(scope, params), current !== null);
  }

  function oninput() {
    clearTimeout(timer);
    timer = setTimeout(apply, 250);
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key === "Enter") {
      apply();
    } else if (e.key === "Escape") {
      value = "";
      apply();
      input.blur();
    }
  }

  // "/" focuses the box from anywhere, as on many sites.
  function onWindowKeydown(e: KeyboardEvent) {
    if (e.key !== "/" || e.metaKey || e.ctrlKey || e.altKey) return;
    const t = e.target as HTMLElement;
    if (t.closest("input, textarea, select, [contenteditable]")) return;
    e.preventDefault();
    input.focus();
    input.select();
  }
</script>

<svelte:window onkeydown={onWindowKeydown} />

<label class="box">
  <Icon name="search" size={17} />
  <input
    bind:this={input}
    bind:value
    {oninput}
    {onkeydown}
    type="search"
    placeholder={scope ? `Search in ${baseName(scope)}` : "Search all files"}
    aria-label="Search"
    autocomplete="off"
    spellcheck="false"
  />
  {#if value}
    <button
      type="button"
      title="Clear"
      onclick={() => {
        value = "";
        apply();
      }}><Icon name="close" size={15} /></button
    >
  {/if}
</label>

<style>
  .box {
    display: flex;
    align-items: center;
    gap: 0.45rem;
    width: min(100%, 340px);
    padding: 0.3rem 0.6rem;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--tile);
    color: var(--muted);
  }
  .box:focus-within {
    border-color: var(--accent);
    background: var(--bg);
  }
  input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    font-size: 0.9rem;
  }
  input::-webkit-search-cancel-button {
    display: none;
  }
  button {
    display: grid;
    place-items: center;
    padding: 0.1rem;
    border: 0;
    border-radius: 4px;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }
  button:hover {
    color: var(--fg);
    background: var(--hover);
  }
</style>
