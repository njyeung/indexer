<script lang="ts" module>
  import type { IconName } from "./Icon.svelte";

  // One thing to show: a folder's entry or a search result.
  export interface Item {
    key: string;
    name: string;
    path: string; // relative to the watched directory
    isDir: boolean;
    href?: string; // none for what can't be opened (symlinks, special files)
    icon: IconName;
    thumbnail?: string;
    size?: number;
    mtime: string;
    folder?: string; // where it is, for search results
    title: string; // tooltip
  }

  // What a folder's view lets you do to its items. Without it, the grid only shows them.
  export interface Manage {
    selected: Set<string>; // keys
    toggle(item: Item, range: boolean): void;
    dragStart(e: DragEvent, item: Item): void;
    renaming: string | null; // the key being renamed
    startRename(item: Item): void;
    commitRename(item: Item, name: string): void;
    cancelRename(): void;
    remove(item: Item): void;
  }
</script>

<script lang="ts">
  import { dropTarget, endDrag } from "../lib/dnd";
  import { formatDate, formatSize } from "../lib/format";
  import { view } from "../lib/view.svelte";
  import Icon from "./Icon.svelte";

  let { items, manage }: { items: Item[]; manage?: Manage } = $props();

  const anySelected = $derived((manage?.selected.size ?? 0) > 0);

  // Focuses the rename box with the name selected up to its extension, as file managers do.
  function focusName(node: HTMLInputElement) {
    node.focus();
    const dot = node.value.lastIndexOf(".");
    node.setSelectionRange(0, dot > 0 ? dot : node.value.length);
  }

  function renameKeys(e: KeyboardEvent, item: Item) {
    if (e.key === "Enter") manage?.commitRename(item, (e.currentTarget as HTMLInputElement).value);
    else if (e.key === "Escape") manage?.cancelRename();
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

</script>

{#snippet nameOrInput(e: Item)}
  {#if manage?.renaming === e.key}
    <input
      class="rename"
      value={e.name}
      use:focusName
      onkeydown={(ev) => renameKeys(ev, e)}
      onblur={() => manage?.cancelRename()}
      aria-label="New name"
    />
  {:else}
    <span class="name">{e.name}</span>
  {/if}
{/snippet}

{#snippet actions(e: Item)}
  {#if manage}
    <div class="actions">
      <button title="Rename" onclick={() => manage.startRename(e)}><Icon name="rename" size={15} /></button>
      <button title="Delete" onclick={() => manage.remove(e)}><Icon name="delete" size={15} /></button>
    </div>
  {/if}
{/snippet}

{#snippet check(e: Item)}
  {#if manage}
    <input
      type="checkbox"
      class="select"
      checked={manage.selected.has(e.key)}
      onclick={(ev) => manage.toggle(e, ev.shiftKey)}
      aria-label="Select {e.name}"
    />
  {/if}
{/snippet}

<!-- While an item is being renamed it isn't a link, so clicks in the box don't open it. -->
{#if view.mode === "grid"}
  <ul class="grid" class:managing={!!manage} class:any-selected={anySelected}>
    {#each items as e (e.key)}
      <li class:inert={!e.href} class:selected={manage?.selected.has(e.key)}>
        <!-- svelte-ignore a11y_no_static_element_interactions (dragging is a mouse shortcut; the
             buttons and checkbox do the same from the keyboard) -->
        <svelte:element
          this={e.href && manage?.renaming !== e.key ? "a" : "div"}
          href={manage?.renaming === e.key ? undefined : e.href}
          class="card"
          title={e.title}
          draggable={manage && manage.renaming !== e.key ? "true" : undefined}
          ondragstart={(ev: DragEvent) => manage?.dragStart(ev, e)}
          ondragend={endDrag}
          use:dropTarget={manage && e.isDir ? e.path : null}
        >
          <div class="thumb">
            {#if e.thumbnail}
              <img src={e.thumbnail} alt="" loading="lazy" decoding="async" draggable="false" />
            {:else}
              <Icon name={e.icon} size={44} />
            {/if}
          </div>
          {@render nameOrInput(e)}
          {#if e.folder !== undefined}
            <span class="folder">{e.folder || "Top level"}</span>
          {/if}
        </svelte:element>
        {@render check(e)}
        {@render actions(e)}
      </li>
    {/each}
  </ul>
{:else}
  <table class="rows" class:managing={!!manage} class:any-selected={anySelected}>
    <thead>
      <tr>
        {#if manage}<th class="check-col"></th>{/if}
        <th>Name</th><th class="num">Size</th><th>Modified</th>
        {#if manage}<th class="act-col"></th>{/if}
      </tr>
    </thead>
    <tbody>
      {#each items as e (e.key)}
        <tr class:inert={!e.href} class:selected={manage?.selected.has(e.key)}>
          {#if manage}<td class="check-col">{@render check(e)}</td>{/if}
          <td>
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <svelte:element
              this={e.href && manage?.renaming !== e.key ? "a" : "span"}
              href={manage?.renaming === e.key ? undefined : e.href}
              class="row-name"
              title={e.title}
              draggable={manage && manage.renaming !== e.key ? "true" : undefined}
              ondragstart={(ev: DragEvent) => manage?.dragStart(ev, e)}
              ondragend={endDrag}
              use:dropTarget={manage && e.isDir ? e.path : null}
            >
              <span class="row-icon">
                {#if e.thumbnail}
                  <img src={e.thumbnail} alt="" loading="lazy" decoding="async" draggable="false" />
                {:else}
                  <Icon name={e.icon} />
                {/if}
              </span>
              <span class="row-text">
                {@render nameOrInput(e)}
                {#if e.folder}
                  <span class="folder">{e.folder}</span>
                {/if}
              </span>
            </svelte:element>
          </td>
          <td class="num muted">{formatSize(e.size)}</td>
          <td class="muted">{formatDate(e.mtime)}</td>
          {#if manage}<td class="act-col">{@render actions(e)}</td>{/if}
        </tr>
      {/each}
    </tbody>
  </table>
{/if}

<style>
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(150px, 1fr));
    gap: 0.75rem;
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .grid li {
    position: relative;
    border-radius: 8px;
  }
  .card {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    height: 100%;
    padding: 0.4rem;
    border-radius: 8px;
    color: inherit;
    text-decoration: none;
  }
  a.card:hover,
  a.card:focus-visible {
    background: var(--hover);
  }
  .grid li.selected .card {
    background: color-mix(in srgb, var(--accent) 16%, transparent);
    box-shadow: inset 0 0 0 2px var(--accent);
  }
  .thumb {
    display: grid;
    place-items: center;
    aspect-ratio: 1;
    border-radius: 6px;
    background: var(--tile);
    color: var(--muted);
    overflow: hidden;
  }
  .thumb img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .card .name,
  .card .folder {
    text-align: center;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .card .name {
    font-size: 0.85rem;
  }
  .folder {
    margin-top: -0.3rem;
    font-size: 0.75rem;
    color: var(--muted);
  }
  .inert {
    opacity: 0.55;
  }

  /* Checkbox and buttons over a tile: shown on hover, and the checkboxes stay once anything is
     selected, so more can be added without hunting for them. */
  .grid .select {
    position: absolute;
    top: 0.7rem;
    left: 0.7rem;
  }
  .grid .actions {
    position: absolute;
    top: 0.6rem;
    right: 0.6rem;
  }
  .select {
    width: 1.05rem;
    height: 1.05rem;
    margin: 0;
    accent-color: var(--accent);
    cursor: pointer;
  }
  .grid .select,
  .actions {
    opacity: 0;
    transition: opacity 100ms;
  }
  .grid li:hover .select,
  .grid li:focus-within .select,
  .any-selected .select,
  li.selected .select,
  li:hover .actions,
  li:focus-within .actions,
  tr:hover .actions,
  tr:focus-within .actions {
    opacity: 1;
  }
  .actions {
    display: flex;
    gap: 0.25rem;
  }
  .actions button {
    display: grid;
    place-items: center;
    padding: 0.25rem;
    border: 0;
    border-radius: 5px;
    background: rgba(20, 21, 24, 0.72);
    color: #f2f3f5;
    cursor: pointer;
  }
  .actions button:hover {
    background: rgba(20, 21, 24, 0.92);
  }
  .rows .actions button {
    background: none;
    color: var(--muted);
  }
  .rows .actions button:hover {
    background: var(--hover);
    color: var(--fg);
  }

  .rename {
    width: 100%;
    padding: 0.1rem 0.3rem;
    border: 1px solid var(--accent);
    border-radius: 4px;
    background: var(--bg);
    color: var(--fg);
    font: inherit;
    font-size: 0.85rem;
  }

  /* A folder something is being dragged over. */
  .card:global(.drop-over),
  .row-name:global(.drop-over) {
    background: color-mix(in srgb, var(--accent) 22%, transparent);
    box-shadow: inset 0 0 0 2px var(--accent);
  }

  .rows {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.9rem;
  }
  .rows th {
    text-align: left;
    font-weight: 500;
    color: var(--muted);
    padding: 0.4rem 0.5rem;
    border-bottom: 1px solid var(--border);
  }
  .rows td {
    padding: 0.25rem 0.5rem;
    border-bottom: 1px solid var(--border-soft);
    white-space: nowrap;
  }
  .rows tr:not(.inert):hover td {
    background: var(--hover);
  }
  .rows tr.selected td {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
  }
  .rows td:nth-child(2):not(.num),
  .rows:not(.managing) td:first-child {
    width: 100%;
    max-width: 0; /* lets the name cell shrink and ellipsize */
  }
  .check-col {
    width: 1.5rem;
    padding-right: 0 !important;
  }
  .act-col {
    width: 4.5rem;
  }
  .num {
    text-align: right;
  }
  .row-name {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    border-radius: 4px;
    color: inherit;
    text-decoration: none;
  }
  .row-text {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-width: 0;
  }
  .row-text .name,
  .row-text .folder {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .row-text .folder {
    margin-top: 0;
  }
  .row-icon {
    display: grid;
    place-items: center;
    flex: none;
    width: 32px;
    height: 32px;
    border-radius: 4px;
    overflow: hidden;
    color: var(--muted);
  }
  .row-icon img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
</style>
