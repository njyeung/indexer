<script lang="ts">
  import { dirHref } from "../lib/api";
  import { dropTarget } from "../lib/dnd";

  // `linkLast` makes the last crumb a link too, as on a search page, where it leads back to the
  // folder's listing.
  let { path, linkLast = false }: { path: string; linkLast?: boolean } = $props();

  // Each ancestor directory, from the top down. The last segment is the current page.
  const crumbs = $derived.by(() => {
    const parts = path ? path.split("/") : [];
    return parts.map((name, i) => ({ name, path: parts.slice(0, i + 1).join("/") }));
  });
</script>

<nav aria-label="Location">
  <ol>
    <li><a href={dirHref("")} aria-current={crumbs.length === 0 && !linkLast ? "page" : undefined} use:dropTarget={""}>Files</a></li>
    {#each crumbs as c, i (c.path)}
      <li>
        {#if i === crumbs.length - 1 && !linkLast}
          <span aria-current="page" title={c.name} use:dropTarget={c.path}>{c.name}</span>
        {:else}
          <a href={dirHref(c.path)} title={c.name} use:dropTarget={c.path}>{c.name}</a>
        {/if}
      </li>
    {/each}
  </ol>
</nav>

<style>
  ol {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.25rem;
    list-style: none;
    margin: 0;
    padding: 0.85rem 0;
    font-size: 0.95rem;
  }
  li {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    min-width: 0;
  }
  li + li::before {
    content: "/";
    color: var(--muted);
  }
  a,
  span {
    padding: 0.15rem 0.35rem;
    border-radius: 4px;
    max-width: 24ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  a {
    color: var(--muted);
    text-decoration: none;
  }
  a:hover {
    color: var(--fg);
    background: var(--hover);
  }
  li:first-child a {
    font-weight: 600;
    color: var(--fg);
  }
  span {
    font-weight: 600;
  }
  /* A crumb something is being dragged over: dropping moves it, or uploads it, there. */
  a:global(.drop-over),
  span:global(.drop-over) {
    color: var(--fg);
    background: color-mix(in srgb, var(--accent) 22%, transparent);
    box-shadow: inset 0 0 0 2px var(--accent);
  }
</style>
