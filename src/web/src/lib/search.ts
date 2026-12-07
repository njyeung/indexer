// Search, as /api/search does it (see ROUTES.md). A search is a directory's address with a query
// string, /browse/<dir>/?q=...&tag=..., which is passed to the API as it is, plus the scope.

import { ApiError, dirHref } from "./api";

export interface SearchResult {
  path: string;
  size: number;
  mtime: string;
  mime: string | null;
  thumbnail?: string;
  score?: number;
  matched?: string[];
}

export interface SearchPage {
  path: string;
  results: SearchResult[];
  more: boolean;
}

// The query parameters that make a directory's page a search, and that go to the API.
export const SEARCH_PARAMS = ["q", "mime", "tag", "keyword", "camera", "after", "before"] as const;

export function isSearch(query: URLSearchParams): boolean {
  return SEARCH_PARAMS.some((p) => query.getAll(p).some((v) => v !== ""));
}

// The search parameters in `query`, without empty ones or anything else.
export function searchParams(query: URLSearchParams): URLSearchParams {
  const out = new URLSearchParams();
  for (const p of SEARCH_PARAMS) for (const v of query.getAll(p)) if (v !== "") out.append(p, v);
  return out;
}

export async function search(
  scope: string,
  params: URLSearchParams,
  offset: number,
  limit: number,
  signal?: AbortSignal,
): Promise<SearchPage> {
  const q = new URLSearchParams(params);
  if (scope) q.set("path", scope);
  q.set("limit", String(limit));
  if (offset) q.set("offset", String(offset));
  const res = await fetch("/api/search?" + q, { signal });
  if (!res.ok) throw new ApiError(res.status, (await res.text()).trim() || res.statusText);
  return res.json();
}

// The address of a search in `scope`. With no search parameters, it's the directory's listing.
export function searchHref(scope: string, params: URLSearchParams): string {
  const s = searchParams(params).toString();
  return dirHref(scope) + (s ? "?" + s : "");
}

// A copy of `params` with `name` set to `value`, or removed if `value` is empty.
export function withParam(params: URLSearchParams, name: string, value: string): URLSearchParams {
  const out = new URLSearchParams(params);
  out.delete(name);
  if (value) out.set(name, value);
  return out;
}

// A copy of `params` without one value of a repeatable parameter (tag=, keyword=).
export function withoutValue(params: URLSearchParams, name: string, value: string): URLSearchParams {
  const out = new URLSearchParams();
  for (const [k, v] of params) if (!(k === name && v === value)) out.append(k, v);
  return out;
}
