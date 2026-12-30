// Debounced Docker Hub repository search state shared by the Pull image and Run container dialogs.
import { cleanup, signal, type Signal } from "nsh";
import type { ImageSearchResult } from "wsldesktop-native";
import { backend } from "../store/appStore";
import { formatError } from "./errors";

const HUB_SEARCH_DEBOUNCE_MS = 250;

/** Reactive Docker Hub search state owned by the calling component. */
export interface ImageSearch {
  query: Signal<string>;
  results: Signal<ImageSearchResult[]>;
  loading: Signal<boolean>;
  error: Signal<string | null>;
  /** The trimmed query of the latest completed request. */
  settled: Signal<string>;
  /** Updates the query and schedules a debounced search (an empty query clears results). */
  setQuery: (value: string) => void;
  /** Cancels the pending debounce and searches immediately (Enter or Search button). */
  submit: (raw?: string) => void;
}

/**
 * Creates search state owned by the calling component: typing schedules a debounced request,
 * `submit` searches at once, stale responses are dropped, and cleanup cancels pending work.
 */
export function createImageSearch(): ImageSearch {
  const query = signal("");
  const results = signal<ImageSearchResult[]>([]);
  const loading = signal(false);
  const error = signal<string | null>(null);
  const settled = signal("");
  let seq = 0;
  let timer: number | undefined;
  let disposed = false;

  const search = async (raw?: string) => {
    const q = (raw ?? query()).trim();
    if (!q) {
      seq++;
      results.set([]);
      error.set(null);
      loading.set(false);
      settled.set("");
      return;
    }
    const current = ++seq;
    loading.set(true);
    error.set(null);
    try {
      const list = await backend.searchImages(q);
      if (disposed || current !== seq) return;
      results.set(list);
      settled.set(q);
    } catch (err) {
      if (disposed || current !== seq) return;
      results.set([]);
      error.set(formatError(err));
      settled.set(q);
    } finally {
      if (!disposed && current === seq) loading.set(false);
    }
  };

  const cancelPending = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const setQuery = (value: string) => {
    query.set(value);
    cancelPending();
    if (!value.trim()) {
      void search("");
      return;
    }
    // Drop any response still in flight for an older query before the debounce elapses.
    seq++;
    timer = setTimeout(() => {
      timer = undefined;
      void search();
    }, HUB_SEARCH_DEBOUNCE_MS);
  };

  const submit = (raw?: string) => {
    if (raw !== undefined) query.set(raw);
    cancelPending();
    void search(raw);
  };

  cleanup(() => {
    disposed = true;
    cancelPending();
  });

  return { query, results, loading, error, settled, setQuery, submit };
}
