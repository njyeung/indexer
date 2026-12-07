<script lang="ts">
  import { fileUrl, text, type FileHead, type Info } from "../lib/api";
  import { formatSize, kindOfName } from "../lib/format";
  import type { Ocr } from "../lib/drivers";
  import Icon from "./Icon.svelte";
  import OcrImage from "./OcrImage.svelte";

  let { path, info, head }: { path: string; info: Info | null; head: FileHead } = $props();

  // How much of a text file to show.
  const TEXT_LIMIT = 512 * 1024;

  const TEXT_TYPES = new Set([
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-yaml",
    "application/yaml",
    "application/toml",
    "application/x-sh",
    "application/x-shellscript",
    "application/sql",
  ]);

  // libmagic's answer when there is one: it looked at the bytes. Otherwise the server's, which
  // goes by the extension.
  const mime = $derived((info?.content?.mime ?? head.contentType ?? "").split(";")[0].trim());
  const thumbnail = $derived(
    (info?.drivers.thumbnail as { url?: string } | undefined)?.url ?? null,
  );
  const ocr = $derived((info?.drivers.ocr as Ocr | undefined) ?? null);
  const empty = $derived(head.size === 0 || mime === "inode/x-empty" || mime === "application/x-empty");

  type Mode = "image" | "video" | "audio" | "pdf" | "text" | "none";
  const mode = $derived.by((): Mode => {
    if (empty) return "none";
    if (mime.startsWith("image/")) return "image";
    if (mime.startsWith("video/")) return "video";
    if (mime.startsWith("audio/")) return "audio";
    if (mime === "application/pdf") return "pdf";
    if (mime.startsWith("text/") || TEXT_TYPES.has(mime)) return "text";
    // No type from either: go by the name, which the server's Content-Type already did.
    if (!mime) {
      const k = kindOfName(path);
      if (k === "image" || k === "video" || k === "audio" || k === "pdf" || k === "text") return k;
    }
    return "none";
  });

  // Set when the browser can't show the file after all (HEIC in most browsers, RAW, AVI…).
  let failed = $state(false);

  let textState = $state<{ text: string; truncated: boolean } | null>(null);
  let textError = $state<string | null>(null);
  $effect(() => {
    if (mode !== "text") return;
    const ctl = new AbortController();
    text(path, TEXT_LIMIT, ctl.signal).then(
      (t) => (textState = t),
      (e) => {
        if (!ctl.signal.aborted) textError = String(e.message ?? e);
      },
    );
    return () => ctl.abort();
  });

  const src = $derived(fileUrl(path));
</script>

{#if mode === "image" && !failed}
  <div class="media">
    <OcrImage {src} {ocr} onerror={() => (failed = true)} />
  </div>
{:else if mode === "video" && !failed}
  <div class="media">
    <!-- svelte-ignore a11y_media_has_caption -->
    <video {src} controls preload="metadata" poster={thumbnail ?? undefined} onerror={() => (failed = true)}></video>
  </div>
{:else if mode === "audio" && !failed}
  <div class="audio">
    <div class="audio-art"><Icon name="audio" size={64} /></div>
    <audio {src} controls preload="metadata" onerror={() => (failed = true)}></audio>
  </div>
{:else if mode === "pdf"}
  <iframe class="pdf" {src} title={path}></iframe>
{:else if mode === "text"}
  {#if textError}
    <p class="message">Couldn't load the text: {textError}</p>
  {:else if textState}
    <pre class="text">{textState.text}</pre>
    {#if textState.truncated}
      <p class="muted note">
        Showing the first {formatSize(TEXT_LIMIT)} of {formatSize(head.size)}. Download the file to see all of it.
      </p>
    {/if}
  {:else}
    <p class="message muted">Loading…</p>
  {/if}
{:else}
  <div class="fallback">
    {#if thumbnail}
      <img class="fallback-thumb" src={thumbnail} alt="" />
    {:else}
      <div class="fallback-icon"><Icon name={kindOfName(path)} size={72} /></div>
    {/if}
    <p class="muted">
      {#if empty}
        This file is empty.
      {:else if failed}
        Your browser can't show this {mode} file{thumbnail ? ", so this is a preview" : ""}.
      {:else}
        There's no preview for {mime ? `this type (${mime})` : "this file"}{thumbnail ? " beyond the thumbnail" : ""}.
      {/if}
    </p>
    {#if !empty}
      <a class="btn primary" href={fileUrl(path, true)} download><Icon name="download" size={18} /><span>Download</span></a>
    {/if}
  </div>
{/if}

<style>
  .media {
    display: grid;
    place-items: center;
    background: var(--stage);
    border-radius: 8px;
    min-height: 50vh;
    overflow: hidden;
  }
  .media video {
    display: block;
    max-width: 100%;
    max-height: calc(100vh - 9rem);
    object-fit: contain;
  }
  .media video {
    width: 100%;
  }
  .audio {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 1.5rem;
    padding: 3rem 1rem;
    background: var(--tile);
    border-radius: 8px;
  }
  .audio-art {
    color: var(--muted);
  }
  .audio audio {
    width: min(100%, 520px);
  }
  .pdf {
    width: 100%;
    height: calc(100vh - 9rem);
    border: 1px solid var(--border);
    border-radius: 8px;
    background: white;
  }
  .text {
    margin: 0;
    padding: 1rem;
    background: var(--tile);
    border-radius: 8px;
    font-size: 0.85rem;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: calc(100vh - 9rem);
    overflow: auto;
  }
  .note {
    font-size: 0.85rem;
  }
  .fallback {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 1rem;
    padding: 3rem 1rem;
    background: var(--tile);
    border-radius: 8px;
    text-align: center;
  }
  .fallback-thumb {
    max-width: min(100%, 480px);
    max-height: 50vh;
    border-radius: 6px;
  }
  .fallback-icon {
    color: var(--muted);
  }
</style>
