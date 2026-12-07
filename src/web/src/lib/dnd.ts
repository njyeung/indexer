// Drag and drop. Items in a folder can be dragged onto another folder (a tile, a row or a
// breadcrumb) to move them there; files dragged in from the desktop are uploaded to wherever
// they're dropped.

import { baseName, joinPath, parentOf } from "./api";
import { move, reason } from "./mutate";
import { toasts } from "./toasts.svelte";
import { uploads } from "./uploads.svelte";

const TYPE = "application/x-indexer-paths";

// What's being dragged from this page, if anything. dragover can't read the drag's data, only its
// types, so the paths are kept here to tell whether a folder can take them.
let dragging: string[] | null = null;
// The one drop target highlighted, so a folder tile inside the folder's background doesn't leave
// both lit.
let active: HTMLElement | null = null;

function highlight(node: HTMLElement | null) {
  if (active === node) return;
  active?.classList.remove("drop-over");
  active = node;
  active?.classList.add("drop-over");
}

export function startDrag(e: DragEvent, paths: string[]) {
  if (!e.dataTransfer) return;
  dragging = paths;
  e.dataTransfer.effectAllowed = "move";
  e.dataTransfer.setData(TYPE, JSON.stringify(paths));
}

export function endDrag() {
  dragging = null;
  highlight(null);
}

// Whether `paths` can go into `dir`: not into themselves or below, and not where they are already.
function canMove(paths: string[], dir: string): boolean {
  return paths.some(
    (p) => parentOf(p) !== dir && dir !== p && !dir.startsWith(p + "/"),
  );
}

function fromDesktop(e: DragEvent): boolean {
  return !dragging && !!e.dataTransfer?.types.includes("Files");
}

// A Svelte action: makes `node` accept drops into the directory `dir`, or nothing if `dir` is null
// (so it can be put on every item and only do something on folders).
export function dropTarget(node: HTMLElement, dir: string | null) {
  let target = dir;

  function over(e: DragEvent) {
    if (target === null) return;
    const internal = dragging !== null;
    if (internal ? !canMove(dragging!, target) : !fromDesktop(e)) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer!.dropEffect = internal ? "move" : "copy";
    highlight(node);
  }

  function leave(e: DragEvent) {
    if (active === node && !node.contains(e.relatedTarget as Node | null)) highlight(null);
  }

  function drop(e: DragEvent) {
    if (target === null) return;
    e.preventDefault();
    e.stopPropagation();
    highlight(null);
    if (dragging) {
      const paths = dragging;
      dragging = null;
      void moveAll(paths, target);
    } else if (e.dataTransfer) {
      // The entries have to be taken now: the browser empties the list once the event is over.
      const entries = [...e.dataTransfer.items]
        .map((i) => (i.kind === "file" ? i.webkitGetAsEntry() : null))
        .filter((x): x is FileSystemEntry => x !== null);
      if (entries.length > 0) void uploads.addEntries(target, entries);
      else uploads.add(target, [...e.dataTransfer.files].map((file) => ({ file, rel: file.name })));
    }
  }

  node.addEventListener("dragover", over);
  node.addEventListener("dragleave", leave);
  node.addEventListener("drop", drop);
  return {
    update(d: string | null) {
      target = d;
    },
    destroy() {
      node.removeEventListener("dragover", over);
      node.removeEventListener("dragleave", leave);
      node.removeEventListener("drop", drop);
      if (active === node) highlight(null);
    },
  };
}

// Moves each of `paths` into `dir`, keeping its name, and says how it went.
export async function moveAll(paths: string[], dir: string) {
  const todo = paths.filter((p) => parentOf(p) !== dir && dir !== p && !dir.startsWith(p + "/"));
  const moved: string[] = [];
  const failed: string[] = [];
  for (const p of todo) {
    try {
      await move(p, joinPath(dir, baseName(p)));
      moved.push(p);
    } catch (e) {
      failed.push(`“${baseName(p)}”: ${reason(e)}`);
    }
  }
  const where = dir ? `“${baseName(dir)}”` : "the top folder";
  if (moved.length > 0)
    toasts.show(`Moved ${moved.length === 1 ? `“${baseName(moved[0])}”` : `${moved.length} items`} to ${where}`);
  for (const f of failed) toasts.error(`Couldn't move ${f}`);
}
