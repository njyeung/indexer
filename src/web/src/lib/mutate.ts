// Changing the tree: the write routes in ROUTES.md. None of them overwrite anything: creating or
// moving onto a name that's taken is a 409.

import { ApiError } from "./api";
import { tree } from "./tree.svelte";

const q = (params: Record<string, string>) => "?" + new URLSearchParams(params);

async function send(method: string, url: string): Promise<void> {
  const res = await fetch(url, { method });
  if (!res.ok) throw new ApiError(res.status, (await res.text()).trim() || res.statusText);
  tree.changed();
}

export const deleteFile = (path: string) => send("DELETE", "/api/file" + q({ path }));

export const deleteDir = (path: string, recursive: boolean) =>
  send("DELETE", "/api/dir" + q(recursive ? { path, recursive: "1" } : { path }));

export const makeDir = (path: string) => send("POST", "/api/dir" + q({ path }));

export const move = (from: string, to: string) => send("POST", "/api/move" + q({ from, to }));

// Uploads `file` as a new file at `path`. XMLHttpRequest rather than fetch, for upload progress.
export function upload(
  path: string,
  file: Blob,
  onProgress: (loaded: number) => void,
): { done: Promise<void>; abort: () => void } {
  const xhr = new XMLHttpRequest();
  const done = new Promise<void>((resolve, reject) => {
    xhr.open("PUT", "/api/file" + q({ path }));
    xhr.upload.onprogress = (e) => onProgress(e.loaded);
    xhr.onload = () => {
      if (xhr.status === 201) {
        tree.changed();
        resolve();
      } else {
        reject(new ApiError(xhr.status, xhr.responseText.trim() || xhr.statusText));
      }
    };
    xhr.onerror = () => reject(new ApiError(0, "network error"));
    xhr.onabort = () => reject(new ApiError(0, "cancelled"));
    xhr.send(file);
  });
  return { done, abort: () => xhr.abort() };
}

// A short, plain reason for a failed change, for a message that names the file.
export function reason(e: unknown): string {
  if (e instanceof ApiError) {
    if (e.status === 409 && e.message === "already exists") return "something with that name is already there";
    return e.message;
  }
  return String((e as Error)?.message ?? e);
}
