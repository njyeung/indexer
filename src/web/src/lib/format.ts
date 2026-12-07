import type { Entry } from "./api";

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

// Directories first, then by name, with numbers in order (img2 before img10).
export function sortEntries(entries: Entry[]): Entry[] {
  return [...entries].sort(
    (a, b) => Number(b.type === "dir") - Number(a.type === "dir") || collator.compare(a.name, b.name),
  );
}

export function formatSize(bytes: number | null | undefined): string {
  if (bytes == null) return "";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let n = bytes;
  let u = -1;
  do {
    n /= 1024;
    u++;
  } while (n >= 1024 && u < units.length - 1);
  return `${n.toFixed(n < 10 ? 1 : 0)} ${units[u]}`;
}

const dateFmt = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

export function formatDate(iso: string | null | undefined): string {
  if (!iso) return "";
  const d = new Date(iso);
  return Number.isNaN(d.getTime()) ? iso : dateFmt.format(d);
}

export function formatDuration(seconds: number | null | undefined): string {
  if (seconds == null) return "";
  const s = Math.round(seconds);
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

export type FileKind = "image" | "video" | "audio" | "text" | "pdf" | "archive" | "file";

const byExtension: Record<string, FileKind> = {};
const kinds: [FileKind, string][] = [
  ["image", "jpg jpeg png gif webp avif bmp tif tiff heic heif jxl svg cr2 cr3 nef arw dng raf orf rw2"],
  ["video", "mp4 m4v mov mkv webm avi wmv mts m2ts mpg mpeg 3gp"],
  ["audio", "mp3 flac wav ogg opus m4a aac wma aiff alac"],
  ["text", "txt md csv json yaml yml toml xml html css js ts log ini conf sh py go rs c cpp h hpp"],
  ["pdf", "pdf"],
  ["archive", "zip tar gz tgz bz2 xz zst 7z rar"],
];
for (const [kind, exts] of kinds) for (const ext of exts.split(" ")) byExtension[ext] = kind;

// A guess from the name alone, for an icon in a listing.
export function kindOfName(name: string): FileKind {
  const dot = name.lastIndexOf(".");
  return (dot > 0 && byExtension[name.slice(dot + 1).toLowerCase()]) || "file";
}
