// The upload queue: files go up a few at a time, each with its progress, and the panel in the
// corner (UploadPanel) shows them. A dropped folder is recreated, folders first, then its files.

import { ApiError, joinPath } from "./api";
import { makeDir, reason, upload } from "./mutate";
import { tree } from "./tree.svelte";
import { toasts } from "./toasts.svelte";

const CONCURRENCY = 3;

export interface Upload {
  id: number;
  path: string; // where it's going, relative to the watched directory
  file: File;
  loaded: number;
  status: "queued" | "uploading" | "done" | "error" | "cancelled";
  error?: string;
}

class Uploads {
  items = $state<Upload[]>([]);
  #next = 0;
  #aborts = new Map<number, () => void>();

  get active(): number {
    return this.items.filter((u) => u.status === "queued" || u.status === "uploading").length;
  }

  // Queues `files` to go into `dir`, each at its own relative path (just its name, unless it came
  // from a dropped folder).
  add(dir: string, files: { file: File; rel: string }[]) {
    for (const { file, rel } of files) {
      this.items.push({ id: this.#next++, path: joinPath(dir, rel), file, loaded: 0, status: "queued" });
    }
    this.#pump();
  }

  // Recreates dropped folders in `dir`, then queues their files. `entries` must have been taken
  // from the drop event while it was being handled; the browser empties the list afterwards.
  async addEntries(dir: string, entries: FileSystemEntry[]) {
    const dirs: string[] = [];
    const files: { file: File; rel: string }[] = [];
    try {
      for (const e of entries) await walk(e, "", dirs, files);
    } catch (e) {
      toasts.error(`Couldn't read what was dropped: ${reason(e)}`);
      return;
    }
    // Parents come before their children, so each one's directory exists when it's made.
    for (const d of dirs) {
      try {
        await makeDir(joinPath(dir, d));
      } catch (e) {
        // Already there: the files go into it all the same.
        if (!(e instanceof ApiError && e.status === 409)) {
          toasts.error(`Couldn't create the folder “${d}”: ${reason(e)}`);
          return;
        }
      }
    }
    this.add(dir, files);
  }

  cancel(id: number) {
    const u = this.items.find((u) => u.id === id);
    if (!u) return;
    if (u.status === "queued") u.status = "cancelled";
    else if (u.status === "uploading") this.#aborts.get(id)?.();
  }

  // Drops finished uploads from the panel; ones still going stay.
  clearFinished() {
    this.items = this.items.filter((u) => u.status === "queued" || u.status === "uploading");
  }

  #pump() {
    let running = this.items.filter((u) => u.status === "uploading").length;
    for (const u of this.items) {
      if (running >= CONCURRENCY) break;
      if (u.status !== "queued") continue;
      running++;
      this.#start(u);
    }
  }

  #start(u: Upload) {
    u.status = "uploading";
    const { done, abort } = upload(u.path, u.file, (n) => (u.loaded = n));
    this.#aborts.set(u.id, abort);
    done.then(
      () => {
        u.status = "done";
        u.loaded = u.file.size;
      },
      (e) => {
        const cancelled = (e as Error).message === "cancelled";
        u.status = cancelled ? "cancelled" : "error";
        if (!cancelled) u.error = reason(e);
      },
    ).finally(() => {
      this.#aborts.delete(u.id);
      this.#pump();
      if (this.active === 0) this.#settled();
    });
  }

  // Once a batch is done, look again a little later: thumbnails appear once the indexer has
  // made them, which takes a moment after the upload.
  #settled() {
    setTimeout(() => tree.changed(), 4000);
  }
}

// Collects the folders (parents first) and files under `entry`.
async function walk(
  entry: FileSystemEntry,
  prefix: string,
  dirs: string[],
  files: { file: File; rel: string }[],
) {
  const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
  if (entry.isFile) {
    const file = await new Promise<File>((res, rej) => (entry as FileSystemFileEntry).file(res, rej));
    files.push({ file, rel });
  } else if (entry.isDirectory) {
    dirs.push(rel);
    const reader = (entry as FileSystemDirectoryEntry).createReader();
    // readEntries gives a batch at a time (100 in Chrome) and an empty one at the end.
    for (;;) {
      const batch = await new Promise<FileSystemEntry[]>((res, rej) => reader.readEntries(res, rej));
      if (batch.length === 0) break;
      for (const child of batch) await walk(child, rel, dirs, files);
    }
  }
}

export const uploads = new Uploads();
