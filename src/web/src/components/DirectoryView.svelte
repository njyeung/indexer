<script lang="ts">
  import { ApiError, dirHref, fileHref, joinPath, list, type Entry } from "../lib/api";
  import { kindOfName, sortEntries } from "../lib/format";
  import { restoreScroll, router } from "../lib/router.svelte";
  import EntryGrid, { type Item } from "./EntryGrid.svelte";
  import ViewToggle from "./ViewToggle.svelte";

  let { path }: { path: string } = $props();

  let entries = $state<Entry[] | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const ctl = new AbortController();
    list(path, ctl.signal).then(
      (l) => {
        entries = sortEntries(l.entries);
        restoreScroll();
      },
      (e) => {
        if (ctl.signal.aborted) return;
        if (e instanceof ApiError && e.status === 400 && e.message === "not a directory") {
          router.go(fileHref(path), true); // a file's address, typed with a trailing slash
          return;
        }
        error = e instanceof ApiError && e.status === 404 ? "This folder doesn't exist." : String(e.message ?? e);
      },
    );
    return () => ctl.abort();
  });

  const items = $derived(
    (entries ?? []).map((e): Item => {
      const p = joinPath(path, e.name);
      return {
        key: e.name,
        name: e.name,
        href: e.type === "dir" ? dirHref(p) : e.type === "file" ? fileHref(p) : undefined,
        icon: e.type === "dir" ? "folder" : e.type === "file" ? kindOfName(e.name) : "symlink",
        thumbnail: e.thumbnail,
        size: e.size,
        mtime: e.mtime,
        title:
          e.type === "symlink" ? "Symbolic link (not followed)" : e.type === "other" ? "Special file" : e.name,
      };
    }),
  );

  const counts = $derived.by(() => {
    if (!entries) return "";
    const dirs = entries.filter((e) => e.type === "dir").length;
    const files = entries.length - dirs;
    const parts = [];
    if (dirs) parts.push(`${dirs} folder${dirs === 1 ? "" : "s"}`);
    if (files) parts.push(`${files} file${files === 1 ? "" : "s"}`);
    return parts.join(", ");
  });
</script>

{#if error}
  <p class="message">{error}</p>
{:else if entries === null}
  <p class="message muted">Loading…</p>
{:else if entries.length === 0}
  <p class="message muted">This folder is empty.</p>
{:else}
  <div class="toolbar">
    <span class="muted">{counts}</span>
    <ViewToggle />
  </div>
  <EntryGrid {items} />
{/if}

<style>
  .toolbar {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 0.75rem;
    font-size: 0.9rem;
  }
</style>
