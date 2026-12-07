// The indexer's HTTP API (see ROUTES.md). Every path is relative to the watched directory, with
// "/" separators; "" is the top.

export type EntryType = "file" | "dir" | "symlink" | "other";

export interface Entry {
  name: string;
  type: EntryType;
  size?: number;
  mtime: string;
  thumbnail?: string;
}

export interface Listing {
  path: string;
  entries: Entry[];
}

export interface Info {
  path: string;
  size: number;
  mtime: string;
  content: { id: number; hash: string; mime: string | null } | null;
  also_at: string[];
  drivers: Record<string, unknown>;
}

// What a HEAD of /api/file says, for when the indexer hasn't got to the file yet.
export interface FileHead {
  size: number | null;
  mtime: string | null;
  contentType: string | null;
}

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

async function check(res: Response): Promise<Response> {
  if (!res.ok) {
    const text = (await res.text()).trim();
    throw new ApiError(res.status, text || res.statusText);
  }
  return res;
}

const q = (path: string) => "?path=" + encodeURIComponent(path);

export async function list(path: string, signal?: AbortSignal): Promise<Listing> {
  const res = await check(await fetch("/api/list" + (path ? q(path) : ""), { signal }));
  return res.json();
}

export async function info(path: string, signal?: AbortSignal): Promise<Info> {
  return (await check(await fetch("/api/info" + q(path), { signal }))).json();
}

export async function head(path: string, signal?: AbortSignal): Promise<FileHead> {
  const res = await check(await fetch(fileUrl(path), { method: "HEAD", signal }));
  const len = res.headers.get("Content-Length");
  const lm = res.headers.get("Last-Modified");
  return {
    size: len === null ? null : Number(len),
    mtime: lm === null ? null : new Date(lm).toISOString(),
    contentType: res.headers.get("Content-Type"),
  };
}

// The first `limit` bytes of a file as text, and whether that was all of it.
export async function text(
  path: string,
  limit: number,
  signal?: AbortSignal,
): Promise<{ text: string; truncated: boolean }> {
  const res = await check(
    await fetch(fileUrl(path), { headers: { Range: `bytes=0-${limit - 1}` }, signal }),
  );
  const buf = await res.arrayBuffer();
  // 206 with a total larger than what we asked for means there's more.
  const total = Number(res.headers.get("Content-Range")?.split("/")[1] ?? buf.byteLength);
  return {
    text: new TextDecoder("utf-8", { fatal: false }).decode(buf),
    truncated: res.status === 206 && total > buf.byteLength,
  };
}

export function fileUrl(path: string, download = false): string {
  return "/api/file" + q(path) + (download ? "&download=1" : "");
}

// --- The app's own URLs: /browse/<dir>/ for a directory, /browse/<file> for a file. ---

export function joinPath(dir: string, name: string): string {
  return dir ? `${dir}/${name}` : name;
}

export function parentOf(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

export function baseName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

const encodePath = (path: string) => path.split("/").map(encodeURIComponent).join("/");

export function dirHref(path: string): string {
  return path ? `/browse/${encodePath(path)}/` : "/browse/";
}

export function fileHref(path: string): string {
  return `/browse/${encodePath(path)}`;
}
