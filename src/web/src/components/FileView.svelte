<script lang="ts">
  import {
    ApiError,
    baseName,
    dirHref,
    fileHref,
    fileUrl,
    head,
    info as getInfo,
    joinPath,
    list,
    parentOf,
    type FileHead,
    type Info,
  } from "../lib/api";
  import { sortEntries } from "../lib/format";
  import { restoreScroll, router } from "../lib/router.svelte";
  import Details from "./Details.svelte";
  import Icon from "./Icon.svelte";
  import Viewer from "./Viewer.svelte";

  let { path }: { path: string } = $props();

  let fileHead = $state<FileHead | null>(null);
  let info = $state<Info | null>(null); // null until loaded, or if the indexer hasn't got to it
  let infoLoaded = $state(false);
  let error = $state<string | null>(null);
  let siblings = $state<string[]>([]); // the files in the same folder, in listing order

  const parent = $derived(parentOf(path));
  const index = $derived(siblings.indexOf(path));
  const prev = $derived(index > 0 ? siblings[index - 1] : null);
  const next = $derived(index >= 0 && index < siblings.length - 1 ? siblings[index + 1] : null);

  $effect(() => {
    const ctl = new AbortController();
    const { signal } = ctl;

    head(path, signal).then(
      (h) => {
        fileHead = h;
        restoreScroll();
      },
      (e) => {
        if (signal.aborted) return;
        if (e instanceof ApiError && e.status === 400 && e.message === "not a regular file") {
          router.go(dirHref(path), true); // a folder's address, typed without the trailing slash
          return;
        }
        error = e instanceof ApiError && e.status === 404 ? "This file doesn't exist." : String(e.message ?? e);
      },
    );
    getInfo(path, signal).then(
      (i) => {
        info = i;
        infoLoaded = true;
      },
      () => {
        // 404: the indexer hasn't recorded it yet. The viewer still works from the HEAD.
        if (!signal.aborted) infoLoaded = true;
      },
    );
    list(parent, signal).then(
      (l) => {
        siblings = sortEntries(l.entries)
          .filter((e) => e.type === "file")
          .map((e) => joinPath(parent, e.name));
      },
      () => {},
    );
    return () => ctl.abort();
  });

  function onkeydown(e: KeyboardEvent) {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
    // Leave the keys alone where they mean something already: media controls, text fields.
    const t = e.target as HTMLElement;
    if (t.closest("video, audio, input, textarea, select, [contenteditable]")) return;
    if (e.key === "ArrowLeft" && prev) router.go(fileHref(prev));
    else if (e.key === "ArrowRight" && next) router.go(fileHref(next));
    else if (e.key === "Escape") router.go(dirHref(parent));
    else return;
    e.preventDefault();
  }
</script>

<svelte:window {onkeydown} />

{#if error}
  <p class="message">{error} <a href={dirHref(parent)}>Back to the folder.</a></p>
{:else}
  <div class="bar">
    <h1 title={baseName(path)}>{baseName(path)}</h1>
    {#if siblings.length > 1 && index >= 0}
      <span class="pos muted">{index + 1} / {siblings.length}</span>
    {/if}
    <a class="btn" class:disabled={!prev} href={prev ? fileHref(prev) : undefined} title="Previous (←)">
      <Icon name="prev" size={18} />
    </a>
    <a class="btn" class:disabled={!next} href={next ? fileHref(next) : undefined} title="Next (→)">
      <Icon name="next" size={18} />
    </a>
    <a class="btn primary" href={fileUrl(path, true)} download title="Download">
      <Icon name="download" size={18} /><span>Download</span>
    </a>
  </div>

  <div class="layout">
    <section class="stage">
      {#if fileHead && infoLoaded}
        <Viewer {path} {info} head={fileHead} />
      {:else}
        <p class="message muted">Loading…</p>
      {/if}
    </section>
    <aside>
      {#if fileHead && infoLoaded}
        <Details {info} head={fileHead} />
      {/if}
    </aside>
  </div>
{/if}

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-bottom: 0.75rem;
  }
  h1 {
    flex: 1;
    min-width: 0;
    margin: 0 0.25rem 0 0;
    font-size: 1.1rem;
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pos {
    font-size: 0.85rem;
    font-variant-numeric: tabular-nums;
  }
  .layout {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 340px;
    gap: var(--pad);
    align-items: start;
  }
  .stage {
    min-height: 50vh;
  }
  aside {
    position: sticky;
    top: 4rem;
    max-height: calc(100vh - 5rem);
    overflow: auto;
  }
  @media (max-width: 860px) {
    .layout {
      grid-template-columns: minmax(0, 1fr);
    }
    aside {
      position: static;
      max-height: none;
    }
  }
</style>
