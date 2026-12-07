// Grid or list, shared by folders and search results, and remembered between visits.

export type ViewMode = "grid" | "list";

class View {
  mode = $state<ViewMode>(localStorage.getItem("view") === "list" ? "list" : "grid");

  set(mode: ViewMode) {
    this.mode = mode;
    localStorage.setItem("view", mode);
  }
}

export const view = new View();
