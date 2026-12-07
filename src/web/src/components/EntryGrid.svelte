<script lang="ts" module>
  import type { IconName } from "./Icon.svelte";

  // One thing to show: a folder's entry or a search result.
  export interface Item {
    key: string;
    name: string;
    href?: string; // none for what can't be opened (symlinks, special files)
    icon: IconName;
    thumbnail?: string;
    size?: number;
    mtime: string;
    folder?: string; // where it is, for search results
    title: string; // tooltip
  }
</script>

<script lang="ts">
  import { formatDate, formatSize } from "../lib/format";
  import { view } from "../lib/view.svelte";
  import Icon from "./Icon.svelte";

  let { items }: { items: Item[] } = $props();
</script>

{#if view.mode === "grid"}
  <ul class="grid">
    {#each items as e (e.key)}
      <li class:inert={!e.href}>
        <svelte:element this={e.href ? "a" : "div"} href={e.href} class="card" title={e.title}>
          <div class="thumb">
            {#if e.thumbnail}
              <img src={e.thumbnail} alt="" loading="lazy" decoding="async" />
            {:else}
              <Icon name={e.icon} size={44} />
            {/if}
          </div>
          <span class="name">{e.name}</span>
          {#if e.folder !== undefined}
            <span class="folder">{e.folder || "Top level"}</span>
          {/if}
        </svelte:element>
      </li>
    {/each}
  </ul>
{:else}
  <table class="rows">
    <thead>
      <tr><th>Name</th><th class="num">Size</th><th>Modified</th></tr>
    </thead>
    <tbody>
      {#each items as e (e.key)}
        <tr class:inert={!e.href}>
          <td>
            <svelte:element this={e.href ? "a" : "span"} href={e.href} class="row-name" title={e.title}>
              <span class="row-icon">
                {#if e.thumbnail}
                  <img src={e.thumbnail} alt="" loading="lazy" decoding="async" />
                {:else}
                  <Icon name={e.icon} />
                {/if}
              </span>
              <span class="row-text">
                <span class="name">{e.name}</span>
                {#if e.folder}
                  <span class="folder">{e.folder}</span>
                {/if}
              </span>
            </svelte:element>
          </td>
          <td class="num muted">{formatSize(e.size)}</td>
          <td class="muted">{formatDate(e.mtime)}</td>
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
  .card {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    padding: 0.4rem;
    border-radius: 8px;
    color: inherit;
    text-decoration: none;
  }
  a.card:hover,
  a.card:focus-visible {
    background: var(--hover);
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
  .rows td:first-child {
    width: 100%;
    max-width: 0; /* lets the name cell shrink and ellipsize */
  }
  .num {
    text-align: right;
  }
  .row-name {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    color: inherit;
    text-decoration: none;
  }
  .row-text {
    display: flex;
    flex-direction: column;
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
