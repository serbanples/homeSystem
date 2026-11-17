import { createApi, storageResumeStore, storageTokenStore } from "@homesystem/api-client";

const listeners = new Set<() => void>();

/** The app's API client: same-origin (served by the gateway), tokens in localStorage. */
export const api = createApi({
  baseUrl: "",
  tokens: storageTokenStore(window.localStorage),
  onLogout: () => listeners.forEach((l) => l()),
});

/** Remembers unfinished resumable uploads across page reloads. */
export const resumeStore = storageResumeStore(window.localStorage);

/** Files at least this big go up in resumable chunks (with progress). */
export const RESUMABLE_THRESHOLD = 4 * 1024 * 1024;

/** Subscribe to "session ended" (refresh failed or logged out elsewhere). */
export function onSessionEnded(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "Something went wrong";
}
