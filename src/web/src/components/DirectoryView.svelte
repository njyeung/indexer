<script lang="ts">
  import { SvelteSet } from "svelte/reactivity";
  import { badName, remove, rename } from "../lib/actions";
  import { ApiError, baseName, dirHref, fileHref, joinPath, list, type Entry } from "../lib/api";
  import { dropTarget, startDrag } from "../lib/dnd";
  import { kindOfName, sortEntries } from "../lib/format";
  import { makeDir, reason } from "../lib/mutate";
  import { restoreScroll, router } from "../lib/router.svelte";
  import { toasts } from "../lib/toasts.svelte";
  import { tree } from "../lib/tree.svelte";
  import { uploads } from "../lib/uploads.svelte";
  import EntryGrid, { type Item, type Manage } from "./EntryGrid.svelte";
  import Icon from "./Icon.svelte";
  import ViewToggle from "./ViewToggle.svelte";

  let { path }: { path: string } = $props();

  let entries = $state<Entry[] | null>(null);
  let error = $state<string | null>(null);

  // Loads the listing: at first, and again whenever this app changes the tree. A reload keeps
  // what's on screen until the new listing arrives, and keeps the scroll position.
  let first = true;
  $effect(() => {
    void tree.version;
    const ctl = new AbortController();
    const initial = first;
    first = false;
    list(path, ctl.signal).then(
      (l) => {
        entries = sortEntries(l.entries);
        error = null;
        // Forget selected items that have gone.
        const names = new Set(l.entries.map((e) => e.name));
        for (const k of selected) if (!names.has(k)) selected.delete(k);
        if (initial) restoreScroll();
      },
      (e) => {
        if (ctl.signal.aborted) return;
        if (initial && e instanceof ApiError && e.status === 400 && e.message === "not a directory") {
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
        path: p,
        isDir: e.type === "dir",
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

  // --- Selection ---

  const selected = new SvelteSet<string>();
  let anchor: string | null = null; // the last item clicked, where a shift-click range starts

  const selectedItems = $derived(items.filter((i) => selected.has(i.key)));

  function toggle(item: Item, range: boolean) {
    const from = anchor === null ? -1 : items.findIndex((i) => i.key === anchor);
    if (range && from >= 0) {
      const to = items.findIndex((i) => i.key === item.key);
      const [a, b] = from < to ? [from, to] : [to, from];
      for (let i = a; i <= b; i++) selected.add(items[i].key);
    } else if (selected.has(item.key)) {
      selected.delete(item.key);
    } else {
      selected.add(item.key);
    }
    anchor = item.key;
  }

  // --- Renaming, deleting, dragging ---

  let renaming = $state<string | null>(null);

  async function removeItems(targets: Item[]) {
    if (await remove(targets.map((t) => ({ path: t.path, isDir: t.isDir })))) {
      for (const t of targets) selected.delete(t.key);
    }
  }

  const manage: Manage = {
    get selected() {
      return selected;
    },
    toggle,
    dragStart(e, item) {
      // Dragging a selected item takes the whole selection with it.
      const paths = selected.has(item.key) ? selectedItems.map((i) => i.path) : [item.path];
      startDrag(e, paths);
    },
    get renaming() {
      return renaming;
    },
    startRename(item) {
      renaming = item.key;
    },
    async commitRename(item, name) {
      renaming = null;
      if ((await rename(item.path, name)) !== null) selected.delete(item.key);
    },
    cancelRename() {
      renaming = null;
    },
    remove(item) {
      void removeItems([item]);
    },
  };

  function onkeydown(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.closest("input, textarea, select, [contenteditable], dialog")) return;
    if ((e.key === "a" || e.key === "A") && (e.ctrlKey || e.metaKey)) {
      for (const i of items) selected.add(i.key);
    } else if (e.key === "Escape" && selected.size > 0) {
      selected.clear();
    } else if (e.key === "Delete" && selected.size > 0) {
      void removeItems(selectedItems);
    } else if (e.key === "F2" && selectedItems.length === 1) {
      renaming = selectedItems[0].key;
    } else {
      return;
    }
    e.preventDefault();
  }

  // --- New folder, upload ---

  let creating = $state(false);
  let newName = $state("");
  let fileInput = $state<HTMLInputElement>();

  async function createFolder() {
    const name = newName.trim();
    const bad = badName(name);
    if (bad) {
      toasts.error(bad);
      return;
    }
    try {
      await makeDir(joinPath(path, name));
      creating = false;
      newName = "";
    } catch (e) {
      toasts.error(`Couldn't create “${name}”: ${reason(e)}`);
    }
  }

  function upload(files: FileList | null) {
    if (files && files.length > 0) uploads.add(path, [...files].map((file) => ({ file, rel: file.name })));
    if (fileInput) fileInput.value = "";
  }

  const counts = $derived.by(() => {
    if (!entries) return "";
    const dirs = entries.filter((e) => e.type === "dir").length;
    const files = entries.length - dirs;
    const parts = [];
    if (dirs) parts.push(`${dirs} folder${dirs === 1 ? "" : "s"}`);
    if (files) parts.push(`${files} file${files === 1 ? "" : "s"}`);
    return parts.join(", ") || "Empty";
  });
</script>

<svelte:window {onkeydown} />

{#if error}
  <p class="message">{error}</p>
{:else if entries === null}
  <p class="message muted">Loading…</p>
{:else}
  <div class="zone" use:dropTarget={path}>
    <div class="toolbar">
      {#if selected.size > 0}
        <div class="selection">
          <span><strong>{selected.size}</strong> selected</span>
          <button class="btn" onclick={() => removeItems(selectedItems)}><Icon name="delete" size={16} /><span>Delete</span></button>
          <button class="btn" onclick={() => selected.clear()}>Clear</button>
        </div>
      {:else}
        <span class="muted">{counts}</span>
      {/if}
      <div class="tools">
        {#if creating}
          <form
            class="newfolder"
            onsubmit={(e) => {
              e.preventDefault();
              void createFolder();
            }}
          >
            <!-- svelte-ignore a11y_autofocus -->
            <input
              bind:value={newName}
              placeholder="Folder name"
              aria-label="New folder name"
              autofocus
              onkeydown={(e) => {
                if (e.key === "Escape") creating = false;
              }}
            />
            <button class="btn primary" type="submit">Create</button>
            <button class="btn" type="button" onclick={() => (creating = false)}>Cancel</button>
          </form>
        {:else}
          <button class="btn" onclick={() => (creating = true)} title="New folder">
            <Icon name="newfolder" size={17} /><span>New folder</span>
          </button>
        {/if}
        <button class="btn" onclick={() => fileInput?.click()} title="Upload files (or drop them here)">
          <Icon name="upload" size={17} /><span>Upload</span>
        </button>
        <input bind:this={fileInput} type="file" multiple hidden onchange={(e) => upload(e.currentTarget.files)} />
        <ViewToggle />
      </div>
    </div>

    {#if entries.length === 0}
      <p class="message muted">This folder is empty. Drop files here to upload them.</p>
    {:else}
      <EntryGrid {items} {manage} />
    {/if}

    <div class="overlay" aria-hidden="true">
      <div><Icon name="upload" size={32} /><span>Drop to upload to {path ? `“${baseName(path)}”` : "the top folder"}</span></div>
    </div>
  </div>
{/if}

<style>
  .zone {
    position: relative;
    min-height: calc(100vh - 6rem);
  }
  .toolbar {
    display: flex;
    justify-content: space-between;
    align-items: center;
    flex-wrap: wrap;
    gap: 0.5rem 1rem;
    min-height: 2.3rem;
    margin-bottom: 0.75rem;
    font-size: 0.9rem;
  }
  .tools,
  .selection,
  .newfolder {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }
  .tools button,
  .selection button {
    cursor: pointer;
    font: inherit;
  }
  .newfolder input {
    width: 12rem;
    padding: 0.3rem 0.5rem;
    border: 1px solid var(--accent);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    font: inherit;
  }
  .newfolder button {
    cursor: pointer;
    font: inherit;
  }
  .overlay {
    position: absolute;
    inset: 0;
    display: none;
    align-items: start;
    justify-items: center;
    border: 2px dashed var(--accent);
    border-radius: 12px;
    background: color-mix(in srgb, var(--accent) 10%, transparent);
    pointer-events: none;
  }
  .overlay div {
    position: sticky;
    top: 40vh;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.5rem;
    padding: 1rem 1.5rem;
    border-radius: 10px;
    background: var(--bg);
    color: var(--accent);
    font-weight: 600;
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.2);
  }
  .zone:global(.drop-over) > .overlay {
    display: grid;
  }
  @media (max-width: 640px) {
    .tools .btn span {
      display: none;
    }
  }
</style>
