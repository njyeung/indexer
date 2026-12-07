// Path-based routing over the History API. /browse/<dir>/ (trailing slash) is a directory and
// /browse/<file> is a file, so the URL alone says which view to show. A directory's query string
// holds a search within it (see lib/search.ts).

export type Route =
  | { kind: "dir"; path: string; query: URLSearchParams }
  | { kind: "file"; path: string }
  | { kind: "notfound" };

function parse(pathname: string, search: string): Route {
  if (!pathname.startsWith("/browse/")) return { kind: "notfound" };
  const rest = pathname.slice("/browse/".length);
  const isDir = rest === "" || rest.endsWith("/");
  const segments = (isDir ? rest.slice(0, -1) : rest).split("/");
  try {
    const path = rest === "" ? "" : segments.map(decodeURIComponent).join("/");
    return isDir
      ? { kind: "dir", path, query: new URLSearchParams(search) }
      : { kind: "file", path };
  } catch {
    return { kind: "notfound" }; // malformed percent-encoding
  }
}

interface HistoryState {
  scroll?: number;
}

const here = () => location.pathname + location.search;

class Router {
  route = $state<Route>(parse(location.pathname, location.search));
  // Where to scroll once the page has loaded: the saved position when going back or forward to an
  // entry, the top for a new one.
  scroll = $state(0);

  constructor() {
    history.scrollRestoration = "manual";
    addEventListener("popstate", (e) => {
      this.route = parse(location.pathname, location.search);
      this.scroll = (e.state as HistoryState | null)?.scroll ?? 0;
    });
    // Follow same-origin links to /browse/ without reloading the page.
    document.addEventListener("click", (e) => {
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey)
        return;
      const a = (e.target as Element).closest("a");
      if (!a || a.target || a.hasAttribute("download") || a.origin !== location.origin) return;
      if (!a.pathname.startsWith("/browse/")) return;
      e.preventDefault();
      this.go(a.pathname + a.search);
    });
  }

  // `href` is a path with an optional query string. `replace` swaps the current history entry
  // rather than adding one, as typing in the search box does after its first change.
  go(href: string, replace = false) {
    if (href === here()) return;
    if (replace) {
      history.replaceState(history.state, "", href);
    } else {
      // Remember where this page was scrolled to, for when the user comes back to it.
      history.replaceState({ scroll: scrollY } satisfies HistoryState, "");
      history.pushState({}, "", href);
      this.scroll = 0;
    }
    this.route = parse(location.pathname, location.search);
  }
}

export const router = new Router();

// Restores the scroll position for the current history entry, once its content is on the page.
export function restoreScroll() {
  requestAnimationFrame(() => scrollTo(0, router.scroll));
}
