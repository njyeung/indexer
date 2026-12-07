<script lang="ts">
  import { fileHref, type FileHead, type Info } from "../lib/api";
  import { searchHref } from "../lib/search";
  import type { MediaInfo, MediaStream, Ocr, ScoredTerms } from "../lib/drivers";
  import { formatDate, formatDuration, formatSize } from "../lib/format";

  let { info, head }: { info: Info | null; head: FileHead } = $props();

  // Drivers with their own section below; the rest are shown as JSON. The thumbnail is already
  // on show in the listing and the viewer.
  const KNOWN = new Set(["thumbnail", "media_info", "image_tags", "keywords", "ocr"]);

  const d = $derived(info?.drivers ?? {});
  const media = $derived(d.media_info as MediaInfo | undefined);
  const imageTags = $derived(d.image_tags as ScoredTerms | undefined);
  const keywords = $derived(d.keywords as ScoredTerms | undefined);
  const ocr = $derived(d.ocr as Ocr | undefined);
  const others = $derived(Object.entries(d).filter(([name]) => !KNOWN.has(name)));

  const camera = $derived.by(() => {
    if (!media) return "";
    const make = media.make ?? "";
    const model = media.model ?? "";
    // Many cameras repeat the make in the model ("Canon" / "Canon EOS R5").
    return model.toLowerCase().startsWith(make.toLowerCase()) ? model : `${make} ${model}`.trim();
  });

  const exposure = $derived.by(() => {
    const p = media?.photo;
    if (!p) return "";
    const parts: string[] = [];
    if (p.exposure_time != null)
      parts.push(p.exposure_time >= 1 ? `${p.exposure_time} s` : `1/${Math.round(1 / p.exposure_time)} s`);
    if (p.f_number != null) parts.push(`f/${p.f_number}`);
    if (p.iso != null) parts.push(`ISO ${p.iso}`);
    if (p.focal_length != null)
      parts.push(
        `${p.focal_length} mm` +
          (p.focal_length_35mm && p.focal_length_35mm !== Math.round(p.focal_length)
            ? ` (${p.focal_length_35mm} mm equiv.)`
            : ""),
      );
    if (p.exposure_bias) parts.push(`${p.exposure_bias > 0 ? "+" : ""}${p.exposure_bias} EV`);
    return parts.join(" · ");
  });

  function streamSummary(s: MediaStream): string {
    const parts = [s.codec, s.profile].filter(Boolean) as string[];
    if (s.type === "video") {
      if (s.width && s.height) parts.push(`${s.width}×${s.height}`);
      if (s.frame_rate) parts.push(`${+s.frame_rate.toFixed(3)} fps`);
      if (s.hdr) parts.push(s.hdr);
    } else if (s.type === "audio") {
      if (s.sample_rate) parts.push(`${s.sample_rate / 1000} kHz`);
      if (s.channel_layout) parts.push(s.channel_layout);
      else if (s.channels) parts.push(`${s.channels} ch`);
    }
    if (s.language && s.language !== "und") parts.push(s.language);
    if (s.bit_rate) parts.push(`${Math.round(s.bit_rate / 1000)} kb/s`);
    return parts.join(" · ");
  }

  // A search of everything for one value, from a tag, keyword or camera here.
  const find = (param: string, value: string) => searchHref("", new URLSearchParams({ [param]: value }));

  const hasTags = (t: Record<string, unknown> | null | undefined): t is Record<string, unknown> =>
    !!t && Object.keys(t).length > 0;
  const show = (v: unknown) => (typeof v === "string" ? v : JSON.stringify(v));
  const mapHref = (lat: number, lon: number) =>
    `https://www.openstreetmap.org/?mlat=${lat}&mlon=${lon}#map=15/${lat}/${lon}`;
</script>

<section>
  <h2>File</h2>
  <dl>
    <dt>Size</dt>
    <dd>{formatSize(info?.size ?? head.size)}</dd>
    <dt>Modified</dt>
    <dd>{formatDate(info?.mtime ?? head.mtime)}</dd>
    {#if info?.content?.mime ?? head.contentType}
      <dt>Type</dt>
      <dd>{info?.content?.mime ?? head.contentType}</dd>
    {/if}
    {#if info?.content}
      <dt>Hash</dt>
      <dd class="mono" title={info.content.hash}>{info.content.hash.slice(0, 16)}…</dd>
    {/if}
  </dl>
  {#if !info}
    <p class="muted note">The indexer hasn't recorded this file yet.</p>
  {:else if !info.content}
    <p class="muted note">The indexer hasn't read this file yet.</p>
  {/if}
  {#if info && info.also_at.length > 0}
    <h3>Same content at</h3>
    <ul class="paths">
      {#each info.also_at as p (p)}
        <li><a href={fileHref(p)} title={p}>{p}</a></li>
      {/each}
    </ul>
  {/if}
</section>

{#if media}
  <section>
    <h2>{media.kind === "image" ? "Photo" : media.kind === "video" ? "Video" : "Audio"}</h2>
    <dl>
      {#if media.av?.title}<dt>Title</dt><dd>{media.av.title}</dd>{/if}
      {#if media.av?.artist}<dt>Artist</dt><dd>{media.av.artist}</dd>{/if}
      {#if media.av?.album}<dt>Album</dt><dd>{media.av.album}</dd>{/if}
      {#if media.av?.date}<dt>Released</dt><dd>{media.av.date}</dd>{/if}
      {#if media.width && media.height}<dt>Dimensions</dt><dd>{media.width} × {media.height}</dd>{/if}
      {#if media.av?.duration}<dt>Duration</dt><dd>{formatDuration(media.av.duration)}</dd>{/if}
      {#if media.created}<dt>Taken</dt><dd>{formatDate(media.created)}</dd>{/if}
      {#if camera}
        <dt>Camera</dt>
        <dd><a href={find("camera", media.model ?? media.make ?? camera)} title="Find everything from this camera">{camera}</a></dd>
      {/if}
      {#if media.photo?.lens}<dt>Lens</dt><dd>{media.photo.lens}</dd>{/if}
      {#if exposure}<dt>Exposure</dt><dd>{exposure}</dd>{/if}
      {#if media.photo?.flash}<dt>Flash</dt><dd>Fired</dd>{/if}
      {#if media.latitude != null && media.longitude != null}
        <dt>Location</dt>
        <dd>
          <a href={mapHref(media.latitude, media.longitude)} target="_blank" rel="noreferrer noopener">
            {media.latitude.toFixed(5)}, {media.longitude.toFixed(5)}
          </a>{#if media.altitude != null}<span class="muted"> · {Math.round(media.altitude)} m</span>{/if}
        </dd>
      {/if}
      {#if media.av}
        <dt>Format</dt>
        <dd>{media.av.format_name ?? media.av.format}{#if media.av.bit_rate} · {Math.round(media.av.bit_rate / 1000)} kb/s{/if}</dd>
      {/if}
      {#if media.photo?.software}<dt>Software</dt><dd>{media.photo.software}</dd>{/if}
    </dl>

    {#if media.av && media.av.streams.length > 0}
      <h3>Streams</h3>
      <ul class="plain">
        {#each media.av.streams as s (s.stream)}
          <li><span class="tag-kind">{s.type}</span> {streamSummary(s)}</li>
        {/each}
      </ul>
    {/if}
    {#if media.av && media.av.chapters.length > 0}
      <details open>
        <summary>{media.av.chapters.length} chapters</summary>
        <ol class="plain">
          {#each media.av.chapters as c, i (i)}
            <li><span class="mono muted">{formatDuration(c.start)}</span> {c.title ?? `Chapter ${i + 1}`}</li>
          {/each}
        </ol>
      </details>
    {/if}
    {#if hasTags(media.tags)}
      <details open>
        <summary>All {media.kind === "image" ? "EXIF" : "metadata"} tags ({Object.keys(media.tags).length})</summary>
        <dl class="small">
          {#each Object.entries(media.tags) as [k, v] (k)}
            <dt>{k}</dt>
            <dd>{show(v)}</dd>
          {/each}
        </dl>
      </details>
    {/if}
  </section>
{/if}

{#if imageTags}
  <section>
    <h2>Tags</h2>
    <ul class="chips">
      {#each imageTags as t (t.tag)}
        <li><a href={find("tag", t.tag ?? "")} title="Find everything tagged “{t.tag}” (score {t.score.toFixed(2)})">{t.tag}</a></li>
      {/each}
    </ul>
  </section>
{/if}

{#if keywords}
  <section>
    <h2>Keywords</h2>
    <ul class="chips">
      {#each keywords as k (k.keyword)}
        <li><a href={find("keyword", k.keyword ?? "")} title="Find everything with the keyword “{k.keyword}” (score {k.score.toFixed(2)})">{k.keyword}</a></li>
      {/each}
    </ul>
  </section>
{/if}

{#if ocr && ocr.text}
  <section>
    <h2>Text in image</h2>
    <details open>
      <summary>{ocr.lines.length} line{ocr.lines.length === 1 ? "" : "s"}</summary>
      <pre class="ocr">{ocr.text}</pre>
    </details>
  </section>
{/if}

{#each others as [name, data] (name)}
  <section>
    <h2>{name}</h2>
    <details open>
      <summary>Raw data</summary>
      <pre class="ocr">{JSON.stringify(data, null, 2)}</pre>
    </details>
  </section>
{/each}

<style>
  section {
    padding-bottom: 1rem;
    margin-bottom: 1rem;
    border-bottom: 1px solid var(--border-soft);
  }
  section:last-child {
    border-bottom: 0;
  }
  h2 {
    margin: 0 0 0.6rem;
    font-size: 0.8rem;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
  }
  h3 {
    margin: 0.9rem 0 0.4rem;
    font-size: 0.85rem;
    font-weight: 600;
  }
  dl {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 0.3rem 0.9rem;
    margin: 0;
    font-size: 0.88rem;
  }
  dt {
    color: var(--muted);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  dl.small {
    margin-top: 0.5rem;
    font-size: 0.78rem;
  }
  .mono {
    font-family: var(--mono);
    font-size: 0.82rem;
  }
  .note {
    font-size: 0.85rem;
    margin: 0.6rem 0 0;
  }
  .paths,
  .plain {
    margin: 0;
    padding: 0;
    list-style: none;
    font-size: 0.85rem;
  }
  .paths li,
  .plain li {
    padding: 0.15rem 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .plain li {
    white-space: normal;
  }
  .tag-kind {
    display: inline-block;
    min-width: 3.2rem;
    color: var(--muted);
  }
  details {
    margin-top: 0.7rem;
    font-size: 0.85rem;
  }
  summary {
    cursor: pointer;
    color: var(--muted);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .chips a {
    display: block;
    padding: 0.15rem 0.55rem;
    border-radius: 999px;
    background: var(--tile);
    color: var(--fg);
    font-size: 0.82rem;
    text-decoration: none;
  }
  .chips a:hover {
    background: var(--hover);
  }
  .ocr {
    margin: 0.5rem 0 0;
    padding: 0.6rem;
    background: var(--tile);
    border-radius: 6px;
    font-size: 0.8rem;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 40vh;
    overflow: auto;
  }
</style>
