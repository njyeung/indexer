<script lang="ts">
  import { copyText } from "../lib/clipboard";
  import type { Ocr } from "../lib/drivers";

  // An image with its OCR lines on top. While the pointer is over the image, each line's outline
  // shows faintly; over a line, the rest of the image dims and the line's text is shown.
  let { src, ocr, onerror }: { src: string; ocr: Ocr | null; onerror: () => void } = $props();

  let natural = $state<{ w: number; h: number } | null>(null);
  let hovered = $state<number | null>(null);
  // The line the dimming leaves clear. It outlives `hovered`, so the dimming can fade out around
  // the line just left rather than over it.
  let hole = $state<number | null>(null);
  // The line just copied, and whether that worked, for the label to say so.
  let copied = $state<{ line: number; ok: boolean } | null>(null);
  let copiedTimer: ReturnType<typeof setTimeout> | undefined;

  async function copy(i: number) {
    const ok = await copyText(lines[i].text);
    copied = { line: i, ok };
    clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => (copied = null), 1500);
  }

  // OCR coordinates are pixels of the upright image, as the browser shows it. If the loaded
  // image's shape doesn't match (it changed since, or the browser didn't apply the EXIF
  // orientation), the boxes would land in the wrong places, so they're left off.
  const lines = $derived.by(() => {
    if (!ocr || ocr.lines.length === 0 || !natural || !ocr.width || !ocr.height) return [];
    const ratio = ocr.width / ocr.height;
    if (Math.abs(natural.w / natural.h - ratio) / ratio > 0.02) return [];
    return ocr.lines.map((l) => {
      const quad = Array.isArray(l.quad) && l.quad.length === 4 ? l.quad : null;
      const pts = quad ?? [
        [l.x, l.y],
        [l.x + l.w, l.y],
        [l.x + l.w, l.y + l.h],
        [l.x, l.y + l.h],
      ];
      return { ...l, points: pts.map(([x, y]) => `${x},${y}`).join(" ") };
    });
  });

  // Where the hovered line's text goes: under its box, or over it near the bottom of the image;
  // and anchored to whichever side keeps it on the image.
  const label = $derived.by(() => {
    if (hovered === null || !ocr) return null;
    const l = lines[hovered];
    if (!l) return null;
    const pct = (v: number, of: number) => `${(v / of) * 100}%`;
    const below = l.y + l.h < ocr.height * 0.8;
    const fromRight = l.x + l.w / 2 > ocr.width * 0.6;
    return {
      text: l.text,
      copied: copied?.line === hovered ? copied.ok : null,
      score: l.score,
      style: [
        below ? `top: calc(${pct(l.y + l.h, ocr.height)} + 6px)` : `bottom: calc(${pct(ocr.height - l.y, ocr.height)} + 6px)`,
        fromRight ? `right: ${pct(ocr.width - (l.x + l.w), ocr.width)}` : `left: ${pct(l.x, ocr.width)}`,
      ].join("; "),
    };
  });

  // Whether the image is light overall, so the outlines are drawn dark rather than white.
  let light = $state(false);

  function onload(e: Event) {
    const img = e.currentTarget as HTMLImageElement;
    natural = { w: img.naturalWidth, h: img.naturalHeight };
    if (ocr && ocr.lines.length > 0) light = averageLuminance(img) > 0.6;
  }

  // The image's mean relative luminance, 0 to 1, from a small copy of it. The file is served from
  // this origin, so the canvas isn't tainted and its pixels can be read.
  function averageLuminance(img: HTMLImageElement): number {
    const size = 48;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = size;
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) return 0;
    try {
      ctx.drawImage(img, 0, 0, size, size);
      const px = ctx.getImageData(0, 0, size, size).data;
      let sum = 0;
      for (let i = 0; i < px.length; i += 4) {
        sum += 0.2126 * px[i] + 0.7152 * px[i + 1] + 0.0722 * px[i + 2];
      }
      return sum / (size * size) / 255;
    } catch {
      return 0; // unreadable: keep the white outlines
    }
  }
</script>

<div class="wrap" class:light>
  <img {src} alt="" {onload} {onerror} />
  {#if ocr && lines.length > 0}
    <svg
      viewBox="0 0 {ocr.width} {ocr.height}"
      preserveAspectRatio="none"
      role="presentation"
      onpointerleave={() => (hovered = null)}
    >
      <defs>
        <mask id="ocr-hole" maskUnits="userSpaceOnUse">
          <rect width={ocr.width} height={ocr.height} fill="white" />
          {#if hole !== null && lines[hole]}
            <polygon points={lines[hole].points} fill="black" />
          {/if}
        </mask>
      </defs>
      <rect class="dim" class:on={hovered !== null} width={ocr.width} height={ocr.height} mask="url(#ocr-hole)" />
      {#each lines as l, i (i)}
        <polygon
          class="box"
          class:active={hovered === i}
          points={l.points}
          role="presentation"
          onpointerenter={() => (hovered = hole = i)}
          onclick={() => copy(i)}
          onpointerleave={() => {
            if (hovered === i) hovered = null;
          }}
        />
      {/each}
    </svg>
    {#if label}
      <div class="label" style={label.style}>
        <span class:status={label.copied !== null} class:bad={label.copied === false}
          >{label.copied === null ? label.text : label.copied ? "COPIED" : "COULDN'T COPY"}</span
        >
      </div>
    {/if}
  {/if}
</div>

<style>
  .wrap {
    position: relative;
    display: inline-block;
    line-height: 0;
  }
  img {
    display: block;
    max-width: 100%;
    max-height: calc(100vh - 9rem);
  }
  svg {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    opacity: 0;
    transition: opacity 120ms;
  }
  .wrap:hover svg {
    opacity: 1;
  }
  .box {
    fill: transparent;
    pointer-events: all;
    cursor: copy;
    stroke: rgba(255, 255, 255, 0.6);
    stroke-width: 2.25px;
    vector-effect: non-scaling-stroke;
    filter: drop-shadow(0 0 1.5px rgba(0, 0, 0, 0.75));
  }
  .box.active {
    stroke: rgba(255, 255, 255, 0.95);
    stroke-width: 3px;
  }
  /* On a light image, dark outlines with a light halo. */
  .light .box {
    stroke: rgba(0, 0, 0, 0.6);
    filter: drop-shadow(0 0 1.5px rgba(255, 255, 255, 0.75));
  }
  .light .box.active {
    stroke: rgba(0, 0, 0, 0.9);
  }
  .dim {
    fill: rgba(0, 0, 0, 0.6);
    pointer-events: none;
    opacity: 0;
    transition: opacity 200ms ease;
  }
  .dim.on {
    opacity: 1;
  }
  .label {
    position: absolute;
    max-width: min(90%, 40rem);
    pointer-events: none;
    line-height: 1.35;
  }
  .label span {
    display: inline-block;
    padding: 0.3rem 0.55rem;
    border-radius: 5px;
    background: rgba(20, 21, 24, 0.92);
    color: #f2f3f5;
    font-size: 0.9rem;
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.35);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .label .status {
    background: #2f8f4e;
    font-weight: 600;
    letter-spacing: 0.04em;
  }
  .label .status.bad {
    background: #b23b3b;
  }
</style>
