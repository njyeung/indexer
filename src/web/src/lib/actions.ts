// Renaming and deleting, shared by folders and the file view.

import { baseName, joinPath, parentOf } from "./api";
import { confirmer } from "./confirm.svelte";
import { deleteDir, deleteFile, move, reason } from "./mutate";
import { toasts } from "./toasts.svelte";

export interface Target {
  path: string;
  isDir: boolean;
}

// Why `name` can't be a file or folder name, or null if it can.
export function badName(name: string): string | null {
  if (!name.trim()) return "A name can't be empty.";
  if (name.includes("/")) return "A name can't contain “/”.";
  if (name === "." || name === "..") return "That name is reserved.";
  return null;
}

// Renames `path` to `name` in the same folder. Returns the new path, or null if it didn't happen
// (the reason has been shown).
export async function rename(path: string, name: string): Promise<string | null> {
  if (name === baseName(path)) return path;
  const bad = badName(name);
  if (bad) {
    toasts.error(bad);
    return null;
  }
  const to = joinPath(parentOf(path), name);
  try {
    await move(path, to);
    return to;
  } catch (e) {
    toasts.error(`Couldn't rename “${baseName(path)}”: ${reason(e)}`);
    return null;
  }
}

// Asks, then deletes `targets`; folders with everything in them. Returns whether anything was
// deleted.
export async function remove(targets: Target[]): Promise<boolean> {
  if (targets.length === 0) return false;
  const dirs = targets.filter((t) => t.isDir).length;
  const one = targets.length === 1 ? targets[0] : null;
  const ok = await confirmer.ask({
    title: one ? `Delete “${baseName(one.path)}”?` : `Delete ${targets.length} items?`,
    body:
      (dirs === 0
        ? ""
        : one
          ? "This folder and everything in it will be deleted. "
          : `${dirs === 1 ? "The folder" : "The folders"} below and everything in ${dirs === 1 ? "it" : "them"} will be deleted. `) +
      "This can't be undone.",
    items: one ? undefined : targets.map((t) => baseName(t.path) + (t.isDir ? "/" : "")),
    action: "Delete",
  });
  if (!ok) return false;

  let deleted = 0;
  for (const t of targets) {
    try {
      await (t.isDir ? deleteDir(t.path, true) : deleteFile(t.path));
      deleted++;
    } catch (e) {
      toasts.error(`Couldn't delete “${baseName(t.path)}”: ${reason(e)}`);
    }
  }
  if (deleted > 0) toasts.show(deleted === 1 && one ? `Deleted “${baseName(one.path)}”` : `Deleted ${deleted} item${deleted === 1 ? "" : "s"}`);
  return deleted > 0;
}
