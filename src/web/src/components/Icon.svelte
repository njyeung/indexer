<script lang="ts" module>
  import type { FileKind } from "../lib/format";

  export type IconName =
    | FileKind
    | "folder"
    | "symlink"
    | "prev"
    | "next"
    | "download"
    | "grid"
    | "list"
    | "search"
    | "close"
    | "upload"
    | "newfolder"
    | "rename"
    | "delete"
    | "check";
</script>

<script lang="ts">
  let { name, size = 20 }: { name: IconName; size?: number } = $props();

  // Simple line icons, 24×24, drawn with the current text colour.
  const paths: Record<IconName, string> = {
    folder: "M3 6.5A1.5 1.5 0 0 1 4.5 5h4.6l2 2h8.4A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z",
    file: "M6 3h8l4 4v14H6zM14 3v4h4",
    image: "M4 5h16v14H4zM4 16l5-5 4 4 2-2 5 5M15.5 9.5a1.5 1.5 0 1 0 0-.01",
    video: "M4 6h12v12H4zM16 10l4-2v8l-4-2",
    audio: "M9 18V6l11-2v12M9 18a3 3 0 1 1-3-3 3 3 0 0 1 3 3zM20 16a3 3 0 1 1-3-3 3 3 0 0 1 3 3",
    text: "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 15h6M9 18h4",
    pdf: "M6 3h8l4 4v14H6zM14 3v4h4M9 13h6M9 16h6",
    archive: "M6 3h12v18H6zM12 3v2M12 7v2M12 11v2M11 15h2v3h-2z",
    symlink: "M6 3h8l4 4v14H6zM14 3v4h4M9 16l6-6M11 10h4v4",
    prev: "M15 5l-7 7 7 7",
    next: "M9 5l7 7-7 7",
    download: "M12 4v11M7 10l5 5 5-5M5 20h14",
    grid: "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
    list: "M4 6h16M4 12h16M4 18h16",
    search: "M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13zM15.5 15.5L20 20",
    close: "M6 6l12 12M18 6L6 18",
    upload: "M12 16V5M7 10l5-5 5 5M5 20h14",
    newfolder: "M3 6.5A1.5 1.5 0 0 1 4.5 5h4.6l2 2h8.4A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5zM12 10v6M9 13h6",
    rename: "M4 20h4L19 9l-4-4L4 16zM13.5 6.5l4 4",
    delete: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v6M14 11v6",
    check: "M5 12.5l4.5 4.5L19 7",
  };
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.6"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"><path d={paths[name]} /></svg
>
