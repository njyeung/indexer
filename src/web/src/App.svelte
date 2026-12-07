<script lang="ts">
  import Breadcrumbs from "./components/Breadcrumbs.svelte";
  import ConfirmDialog from "./components/ConfirmDialog.svelte";
  import Toasts from "./components/Toasts.svelte";
  import UploadPanel from "./components/UploadPanel.svelte";
  import DirectoryView from "./components/DirectoryView.svelte";
  import FileView from "./components/FileView.svelte";
  import SearchBox from "./components/SearchBox.svelte";
  import SearchView from "./components/SearchView.svelte";
  import { baseName, parentOf } from "./lib/api";
  import { router } from "./lib/router.svelte";
  import { isSearch } from "./lib/search";

  const route = $derived(router.route);
  const searching = $derived(route.kind === "dir" && isSearch(route.query));
  // The folder the search box searches: the one on show, or the file's own.
  const scope = $derived(
    route.kind === "dir" ? route.path : route.kind === "file" ? parentOf(route.path) : "",
  );

  $effect(() => {
    const name = route.kind === "notfound" ? "Not found" : route.path ? baseName(route.path) : "Files";
    const q = route.kind === "dir" ? route.query.get("q") : null;
    document.title = searching ? `${q ? `“${q}”` : "Search"} – ${name}` : name;
  });
</script>

<header>
  <Breadcrumbs path={route.kind === "notfound" ? "" : route.path} linkLast={searching} />
  <div class="search"><SearchBox {scope} /></div>
</header>

<main>
  {#if route.kind === "dir"}
    {#key route.path}
      {#if searching}
        <SearchView scope={route.path} query={route.query} />
      {:else}
        <DirectoryView path={route.path} />
      {/if}
    {/key}
  {:else if route.kind === "file"}
    {#key route.path}
      <FileView path={route.path} />
    {/key}
  {:else}
    <p class="message">There's nothing at this address. <a href="/browse/">Go to the top.</a></p>
  {/if}
</main>

<UploadPanel />
<Toasts />
<ConfirmDialog />

<style>
  header {
    position: sticky;
    top: 0;
    z-index: 10;
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: 0 1rem;
    background: var(--bg);
    border-bottom: 1px solid var(--border);
    padding: 0 var(--pad);
  }
  header > :global(nav) {
    flex: 1 1 20rem;
    min-width: 0;
  }
  .search {
    display: flex;
    justify-content: flex-end;
    flex: 0 1 340px;
    padding: 0.5rem 0;
  }
  main {
    padding: var(--pad);
  }
</style>
