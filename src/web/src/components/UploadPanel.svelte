<script lang="ts">
  import { baseName, fileHref, parentOf } from "../lib/api";
  import { formatSize } from "../lib/format";
  import { uploads } from "../lib/uploads.svelte";
  import Icon from "./Icon.svelte";

  let collapsed = $state(false);

  const items = $derived(uploads.items);
  const active = $derived(uploads.active);
  const failed = $derived(items.filter((u) => u.status === "error").length);
  const sent = $derived(items.reduce((n, u) => n + (u.status === "cancelled" ? 0 : u.loaded), 0));
  const total = $derived(items.reduce((n, u) => n + (u.status === "cancelled" ? 0 : u.file.size), 0));

  const title = $derived(
    active > 0
      ? `Uploading ${active} file${active === 1 ? "" : "s"} · ${formatSize(sent)} of ${formatSize(total)}`
      : failed > 0
        ? `${failed} upload${failed === 1 ? "" : "s"} failed`
        : "Uploads done",
  );
</script>

{#if items.length > 0}
  <section class="panel" aria-label="Uploads">
    <header>
      <button class="title" onclick={() => (collapsed = !collapsed)} aria-expanded={!collapsed}>{title}</button>
      {#if active === 0}
        <button class="icon" title="Close" onclick={() => uploads.clearFinished()}><Icon name="close" size={15} /></button>
      {/if}
    </header>
    {#if active > 0}
      <div class="bar"><div style="width: {total ? (sent / total) * 100 : 0}%"></div></div>
    {/if}
    {#if !collapsed}
      <ul>
        {#each items as u (u.id)}
          <li class={u.status}>
            <div class="row">
              {#if u.status === "done"}
                <a href={fileHref(u.path)} title={u.path}>{baseName(u.path)}</a>
              {:else}
                <span class="name" title={u.path}>{baseName(u.path)}</span>
              {/if}
              {#if u.status === "queued" || u.status === "uploading"}
                <button class="icon" title="Cancel" onclick={() => uploads.cancel(u.id)}><Icon name="close" size={13} /></button>
              {:else if u.status === "done"}
                <span class="ok"><Icon name="check" size={15} /></span>
              {/if}
            </div>
            {#if u.status === "uploading"}
              <div class="bar small"><div style="width: {u.file.size ? (u.loaded / u.file.size) * 100 : 100}%"></div></div>
            {:else if u.status === "error"}
              <div class="detail err">{u.error}</div>
            {:else if u.status === "cancelled"}
              <div class="detail muted">Cancelled</div>
            {:else if u.status === "queued"}
              <div class="detail muted">Waiting · to {parentOf(u.path) || "the top folder"}</div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  .panel {
    position: fixed;
    right: 1rem;
    bottom: 1rem;
    z-index: 40;
    width: min(92vw, 22rem);
    border: 1px solid var(--border);
    border-radius: 10px;
    background: var(--bg);
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.25);
    overflow: hidden;
  }
  header {
    display: flex;
    align-items: center;
    gap: 0.25rem;
    padding: 0.5rem 0.5rem 0.5rem 0.8rem;
  }
  .title {
    flex: 1;
    min-width: 0;
    padding: 0;
    border: 0;
    background: none;
    color: var(--fg);
    font: inherit;
    font-size: 0.88rem;
    font-weight: 600;
    text-align: left;
    cursor: pointer;
  }
  .icon {
    display: grid;
    place-items: center;
    padding: 0.2rem;
    border: 0;
    border-radius: 4px;
    background: none;
    color: var(--muted);
    cursor: pointer;
  }
  .icon:hover {
    background: var(--hover);
    color: var(--fg);
  }
  .bar {
    height: 3px;
    background: var(--border-soft);
  }
  .bar div {
    height: 100%;
    background: var(--accent);
    transition: width 150ms linear;
  }
  .bar.small {
    margin-top: 0.3rem;
    border-radius: 2px;
    overflow: hidden;
  }
  ul {
    max-height: 40vh;
    overflow: auto;
    margin: 0;
    padding: 0.25rem 0;
    list-style: none;
    border-top: 1px solid var(--border-soft);
  }
  li {
    padding: 0.35rem 0.8rem;
    font-size: 0.85rem;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  .row .name,
  .row a {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row a {
    color: var(--fg);
    text-decoration: none;
  }
  .row a:hover {
    text-decoration: underline;
  }
  .ok {
    display: grid;
    color: #2f8f4e;
  }
  .detail {
    margin-top: 0.15rem;
    font-size: 0.78rem;
  }
  .err {
    color: #d14c4c;
  }
  li.cancelled .name {
    color: var(--muted);
    text-decoration: line-through;
  }
</style>
