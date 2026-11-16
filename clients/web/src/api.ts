import { createApi, storageTokenStore } from "@homesystem/api-client";

const listeners = new Set<() => void>();

/** The app's API client: same-origin (served by the gateway), tokens in localStorage. */
export const api = createApi({
  baseUrl: "",
  tokens: storageTokenStore(window.localStorage),
  onLogout: () => listeners.forEach((l) => l()),
});

/** Subscribe to "session ended" (refresh failed or logged out elsewhere). */
export function onSessionEnded(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : "Something went wrong";
}
