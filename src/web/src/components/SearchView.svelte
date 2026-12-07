<script lang="ts">
  import { baseName, fileHref, parentOf } from "../lib/api";
  import { kindOfName, type FileKind } from "../lib/format";
  import { restoreScroll, router } from "../lib/router.svelte";
  import {
    search,
    searchHref,
    searchParams,
    withoutValue,
    withParam,
    type SearchResult,
  } from "../lib/search";
  import EntryGrid, { type Item } from "./EntryGrid.svelte";
  import Icon from "./Icon.svelte";
  import ViewToggle from "./ViewToggle.svelte";

  let { scope, query }: { scope: string; query: URLSearchParams } = $props();

  const PAGE = 100;

  const params = $derived(searchParams(query));
  const key = $derived(params.toString());

  let results = $state<SearchResult[] | null>(null);
  let more = $state(false);
  let loading = $state(false);
  let error = $state<string | null>(null);
  let restored = false;

  // A new search replaces the results once it arrives; until then the old ones stay up, so typing
  // doesn't flash an empty page.
  $effect(() => {
    void key;
    const ctl = new AbortController();
    loading = true;
    search(scope, params, 0, PAGE, ctl.signal).then(
      (page) => {
        results = page.results;
        more = page.more;
        error = null;
        loading = false;
        if (!restored) {
          restored = true;
          restoreScroll();
        }
      },
      (e) => {
        if (ctl.signal.aborted) return;
        error = String(e.message ?? e);
        loading = false;
      },
    );
    return () => ctl.abort();
  });

  async function loadMore() {
    if (!results || loading) return;
    loading = true;
    try {
      const page = await search(scope, params, results.length, PAGE);
      results = [...results, ...page.results];
      more = page.more;
    } catch (e) {
      error = String((e as Error).message ?? e);
    } finally {
      loading = false;
    }
  }

  const kindOfMime = (mime: string | null, path: string): FileKind => {
    if (mime?.startsWith("image/")) return "image";
    if (mime?.startsWith("video/")) return "video";
    if (mime?.startsWith("audio/")) return "audio";
    if (mime === "application/pdf") return "pdf";
    if (mime?.startsWith("text/")) return "text";
    return kindOfName(path);
  };

  // A result's folder, relative to the scope: every result is somewhere under it.
  const folderOf = (path: string) => {
    const dir = parentOf(path);
    return scope ? dir.slice(scope.length + 1) : dir;
  };

  const MATCHED: Record<string, string> = {
    name: "name",
    folder: "folder",
    image_tags: "tags",
    keywords: "keywords",
    media: "title/artist/album",
    camera: "camera",
    ocr: "text in image",
  };

  const items = $derived(
    (results ?? []).map(
      (r): Item => ({
        key: r.path,
        name: baseName(r.path),
        path: r.path,
        isDir: false,
        href: fileHref(r.path),
        icon: kindOfMime(r.mime, r.path),
        thumbnail: r.thumbnail,
        size: r.size,
        mtime: r.mtime,
        folder: folderOf(r.path),
        title:
          r.path +
          (r.matched?.length ? `\nMatched: ${r.matched.map((m) => MATCHED[m] ?? m).join(", ")}` : ""),
      }),
    ),
  );

  // --- Filters ---

  const TYPES: [string, string][] = [
    ["", "Any type"],
    ["image/*", "Images"],
    ["video/*", "Videos"],
    ["audio/*", "Audio"],
    ["application/pdf", "PDFs"],
    ["text/*", "Text"],
  ];
  const mime = $derived(params.getAll("mime").join(","));
  const types = $derived(
    TYPES.some(([v]) => v === mime) ? TYPES : [...TYPES, [mime, mime] as [string, string]],
  );

  // The date inputs say From and To, both inclusive; the API's before= excludes the day it names.
  const DAY = /^\d{4}-\d{2}-\d{2}$/;
  const shiftDay = (d: string, by: number) => {
    const t = new Date(d + "T00:00:00Z");
    t.setUTCDate(t.getUTCDate() + by);
    return t.toISOString().slice(0, 10);
  };
  const after = $derived(params.get("after") ?? "");
  const before = $derived(params.get("before") ?? "");
  const from = $derived(DAY.test(after) ? after : "");
  const to = $derived(DAY.test(before) ? shiftDay(before, -1) : "");

  const go = (p: URLSearchParams) => router.go(searchHref(scope, p));

  const chips = $derived([
    ...params.getAll("tag").map((v) => ({ label: "Tag", value: v, href: searchHref(scope, withoutValue(params, "tag", v)) })),
    ...params.getAll("keyword").map((v) => ({ label: "Keyword", value: v, href: searchHref(scope, withoutValue(params, "keyword", v)) })),
    ...params.getAll("camera").map((v) => ({ label: "Camera", value: v, href: searchHref(scope, withoutValue(params, "camera", v)) })),
    // A date the inputs can't show, such as after=2024 from a link.
    ...(after && !from ? [{ label: "From", value: after, href: searchHref(scope, withParam(params, "after", "")) }] : []),
    ...(before && !to ? [{ label: "Before", value: before, href: searchHref(scope, withParam(params, "before", "")) }] : []),
  ]);

  const summary = $derived.by(() => {
    if (!results) return "";
    const n = results.length;
    const count = n === 0 ? "No results" : `${n}${more ? "+" : ""} result${n === 1 && !more ? "" : "s"}`;
    return `${count} in ${scope ? baseName(scope) : "all files"}`;
  });
</script>

<div class="filters">
  <select
    aria-label="Type"
    value={mime}
    onchange={(e) => {
      const v = e.currentTarget.value;
      const p = new URLSearchParams(params);
      p.delete("mime");
      for (const m of v ? v.split(",") : []) p.append("mime", m);
      go(p);
    }}
  >
    {#each types as [value, label] (value)}
      <option {value}>{label}</option>
    {/each}
  </select>
  <label>
    <span class="muted">From</span>
    <input type="date" value={from} max={to || undefined} onchange={(e) => go(withParam(params, "after", e.currentTarget.value))} />
  </label>
  <label>
    <span class="muted">To</span>
    <input
      type="date"
      value={to}
      min={from || undefined}
      onchange={(e) => {
        const v = e.currentTarget.value;
        go(withParam(params, "before", v ? shiftDay(v, 1) : ""));
      }}
    />
  </label>
  {#each chips as c (c.label + c.value)}
    <a class="chip" href={c.href} title="Remove this filter">
      <span class="muted">{c.label}:</span>
      {c.value}
      <Icon name="close" size={13} />
    </a>
  {/each}
</div>

<div class="toolbar">
  <span class="muted">
    {summary}
    {#if scope && results}
      · <a href={searchHref("", params)}>Search everywhere</a>
    {/if}
  </span>
  <ViewToggle />
</div>

{#if error}
  <p class="message">{error}</p>
{:else if results === null}
  <p class="message muted">Searching…</p>
{:else if results.length === 0}
  <p class="message muted">Nothing matches. New files only show up here once the indexer has recorded them.</p>
{:else}
  <div class:stale={loading}>
    <EntryGrid {items} />
  </div>
  {#if more}
    <div class="more">
      <button class="btn" onclick={loadMore} disabled={loading}>{loading ? "Loading…" : "Load more"}</button>
    </div>
  {/if}
{/if}

<style>
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem 0.75rem;
    margin-bottom: 0.75rem;
    font-size: 0.88rem;
  }
  select,
  input[type="date"] {
    padding: 0.25rem 0.4rem;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    font: inherit;
  }
  label {
    display: flex;
    align-items: center;
    gap: 0.35rem;
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.15rem 0.5rem;
    border-radius: 999px;
    background: var(--tile);
    color: var(--fg);
    text-decoration: none;
  }
  .chip:hover {
    background: var(--hover);
  }
  .toolbar {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 1rem;
    margin-bottom: 0.75rem;
    font-size: 0.9rem;
  }
  .stale {
    opacity: 0.6;
    transition: opacity 150ms;
  }
  .more {
    display: flex;
    justify-content: center;
    margin: 1.5rem 0;
  }
  .more button {
    cursor: pointer;
  }
</style>
