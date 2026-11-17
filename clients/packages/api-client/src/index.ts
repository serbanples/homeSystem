/**
 * Typed client for the homeSystem API.
 *
 * Types come from `schema.d.ts`, generated from `api/openapi-v1.json`
 * (`pnpm --filter @homesystem/api-client generate`). The client adds the access
 * token to every request, refreshes it when it's about to expire or the server
 * says 401, and retries once. Only one refresh runs at a time: refresh tokens are
 * single-use and reusing one revokes the session.
 */
import createClient from "openapi-fetch";
import type { components, paths } from "./schema";
import { uploadResumable, UploadError, type ResumableOptions } from "./uploads";

export type { components, paths } from "./schema";
export {
  fingerprint,
  storageResumeStore,
  uploadResumable as uploadResumableWith,
  UploadError,
  type ResumableOptions,
  type ResumeStore,
  type UploadTransport,
} from "./uploads";

type Schemas = components["schemas"];
export type User = Schemas["User"];
export type Role = Schemas["Role"];
export type Session = Schemas["Session"];
export type TokenResponse = Schemas["TokenResponse"];
export type Entry = Schemas["Entry"];
export type EntryKind = Schemas["EntryKind"];
export type Space = Schemas["Space"];
export type ApiErrorBody = Schemas["ApiError"];
export type ErrorCode = Schemas["ErrorCode"];
export type TrashItem = Schemas["TrashItem"];
export type ShareLink = Schemas["ShareLink"];
export type SharedItem = Schemas["SharedItem"];
export type ThumbnailSize = Schemas["ThumbnailSize"];
export type PairStartResponse = Schemas["PairStartResponse"];
export type PairingRequest = Schemas["PairingRequest"];
export type SignInMethod = Schemas["SignInMethod"];

/** Tokens as persisted by a {@link TokenStore}. */
export interface Tokens {
  accessToken: string;
  refreshToken: string;
  /** Access token expiry, epoch milliseconds. */
  expiresAt: number;
  user: User;
}

/** Where tokens live: memory, browser storage, or a mobile secure store. */
export interface TokenStore {
  get(): Tokens | null;
  set(tokens: Tokens | null): void;
}

export function memoryTokenStore(initial: Tokens | null = null): TokenStore {
  let tokens = initial;
  return {
    get: () => tokens,
    set: (t) => {
      tokens = t;
    },
  };
}

/** Persists tokens in `localStorage` (or any Storage-like object). */
export function storageTokenStore(storage: Storage, key = "homesystem.tokens"): TokenStore {
  return {
    get() {
      try {
        const raw = storage.getItem(key);
        return raw ? (JSON.parse(raw) as Tokens) : null;
      } catch {
        return null;
      }
    },
    set(tokens) {
      try {
        if (tokens) storage.setItem(key, JSON.stringify(tokens));
        else storage.removeItem(key);
      } catch {
        // Storage can be unavailable (private mode, quota); stay logged in for this page.
      }
    },
  };
}

/** A non-2xx response from the API, parsed from its standard error body. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: ErrorCode | "network";
  readonly requestId?: string;
  readonly fields?: Record<string, string>;

  constructor(status: number, body: Partial<ApiErrorBody> | null, fallback?: string) {
    super(body?.message ?? fallback ?? `request failed with status ${status}`);
    this.name = "ApiError";
    this.status = status;
    this.code = body?.code ?? (status === 0 ? "network" : "internal");
    this.requestId = body?.requestId;
    this.fields = body?.fields;
  }

  static async fromResponse(response: Response): Promise<ApiError> {
    let body: Partial<ApiErrorBody> | null = null;
    try {
      body = (await response.json()) as Partial<ApiErrorBody>;
    } catch {
      // Not JSON (e.g. a proxy error page).
    }
    return new ApiError(response.status, body);
  }
}

export interface ApiOptions {
  /** Server origin, e.g. `https://home.local` or `""` for same-origin. */
  baseUrl: string;
  tokens: TokenStore;
  /** Called when the session ends (refresh failed or logout). */
  onLogout?: () => void;
  /** Injected for tests or non-browser runtimes. */
  fetch?: typeof globalThis.fetch;
  /** Refresh this long before the access token expires. */
  refreshMarginMs?: number;
  now?: () => number;
}

const API_PREFIX = "/api/v1";
const PUBLIC_PATHS = [
  `${API_PREFIX}/auth/login`,
  `${API_PREFIX}/auth/refresh`,
  `${API_PREFIX}/auth/pair/start`,
  `${API_PREFIX}/auth/pair/poll`,
];

export interface PairOptions {
  /** Called once the code is known: show it (and a QR code) to the user. */
  onCode: (start: PairStartResponse) => void;
  signal?: AbortSignal;
  /** Injected for tests. */
  sleep?: (ms: number) => Promise<void>;
}

export function createApi(options: ApiOptions) {
  const baseFetch = options.fetch ?? globalThis.fetch.bind(globalThis);
  const now = options.now ?? Date.now;
  const margin = options.refreshMarginMs ?? 30_000;
  const origin = options.baseUrl.replace(/\/$/, "");
  const apiBase = `${origin}${API_PREFIX}`;
  let refreshing: Promise<boolean> | null = null;

  function store(response: TokenResponse) {
    options.tokens.set({
      accessToken: response.accessToken,
      refreshToken: response.refreshToken,
      expiresAt: now() + response.expiresIn * 1000,
      user: response.user,
    });
  }

  function endSession() {
    const hadSession = options.tokens.get() !== null;
    options.tokens.set(null);
    if (hadSession) options.onLogout?.();
  }

  async function doRefresh(): Promise<boolean> {
    const current = options.tokens.get();
    if (!current) return false;
    let response: Response;
    try {
      response = await baseFetch(`${apiBase}/auth/refresh`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ refreshToken: current.refreshToken }),
      });
    } catch {
      return false; // offline: keep tokens, the caller sees the original failure
    }
    if (response.ok) {
      store((await response.json()) as TokenResponse);
      return true;
    }
    if (response.status === 401 || response.status === 403) endSession();
    return false;
  }

  /** Refresh the token pair; concurrent callers share one request. */
  function refresh(): Promise<boolean> {
    refreshing ??= doRefresh().finally(() => {
      refreshing = null;
    });
    return refreshing;
  }

  function withAuth(request: Request): Request {
    const tokens = options.tokens.get();
    if (!tokens) return request;
    const headers = new Headers(request.headers);
    headers.set("authorization", `Bearer ${tokens.accessToken}`);
    return new Request(request, { headers });
  }

  /** fetch with auth, proactive refresh, and one retry after a 401. */
  async function authFetch(input: Request): Promise<Response> {
    const path = new URL(input.url, "http://x").pathname;
    if (PUBLIC_PATHS.includes(path)) return baseFetch(input);

    const tokens = options.tokens.get();
    if (tokens && tokens.expiresAt - margin <= now()) await refresh();

    const retryCopy = input.clone();
    const response = await baseFetch(withAuth(input));
    if (response.status !== 401 || !options.tokens.get()) return response;
    if (!(await refresh())) return response;
    return baseFetch(withAuth(retryCopy));
  }

  const client = createClient<paths>({
    baseUrl: apiBase,
    fetch: authFetch,
  });

  /** Unwrap an openapi-fetch result, throwing {@link ApiError} on failure. */
  async function unwrap<T>(
    result: Promise<{ data?: T; error?: unknown; response: Response }>,
  ): Promise<T> {
    let r: { data?: T; error?: unknown; response: Response };
    try {
      r = await result;
    } catch (e) {
      throw new ApiError(0, null, e instanceof Error ? e.message : "network error");
    }
    if (r.response.ok) return r.data as T;
    throw new ApiError(r.response.status, (r.error ?? null) as Partial<ApiErrorBody> | null);
  }

  return {
    /** The raw typed client for any endpoint. */
    client,
    unwrap,
    refresh,

    isLoggedIn: () => options.tokens.get() !== null,
    currentUser: () => options.tokens.get()?.user ?? null,

    async login(username: string, password: string, deviceName?: string): Promise<User> {
      const tokens = await unwrap(
        client.POST("/auth/login", { body: { username, password, deviceName } }),
      );
      store(tokens);
      return tokens.user;
    },

    /**
     * Sign this device in by pairing: shows a code via `onCode`, then waits until a
     * signed-in user approves it at `/pair`. Resolves with the user; throws an
     * {@link ApiError} with code `forbidden` if denied or `not_found` if the code
     * expired.
     */
    async pairDevice(deviceName: string, opts: PairOptions): Promise<User> {
      const sleep = opts.sleep ?? ((ms: number) => new Promise((r) => setTimeout(r, ms)));
      const start = await unwrap(client.POST("/auth/pair/start", { body: { deviceName } }));
      opts.onCode(start);
      for (;;) {
        await sleep(start.interval * 1000);
        opts.signal?.throwIfAborted();
        let result: Schemas["PairPollResponse"];
        try {
          result = await unwrap(client.POST("/auth/pair/poll", { body: { pairingId: start.pairingId } }));
        } catch (e) {
          // Offline for a moment: keep waiting until the code expires.
          if (e instanceof ApiError && e.code === "network") continue;
          throw e;
        }
        if (result.status === "approved" && result.tokens) {
          store(result.tokens);
          return result.tokens.user;
        }
        if (result.status === "denied") {
          throw new ApiError(403, { code: "forbidden", message: "The request was denied." });
        }
      }
    },

    async logout(): Promise<void> {
      try {
        if (options.tokens.get()) await client.POST("/auth/logout");
      } finally {
        endSession();
      }
    },

    /** A file's thumbnail as a JPEG blob, or `null` if it can't have one. */
    async thumbnail(space: Space, path: string, size: ThumbnailSize = "small"): Promise<Blob | null> {
      const url = `${apiBase}/drive/${space}/thumbnail?path=${encodeURIComponent(path)}&size=${size}`;
      const response = await authFetch(new Request(url));
      if (response.status === 404) return null;
      if (!response.ok) throw await ApiError.fromResponse(response);
      return response.blob();
    },

    /** URLs for a share link's public endpoints (no token needed; open them directly). */
    publicUrls(token: string) {
      const base = `${apiBase}/drive/public/${encodeURIComponent(token)}`;
      const q = (path: string) => `path=${encodeURIComponent(path)}`;
      return {
        info: base,
        entries: (path: string) => `${base}/entries?${q(path)}&limit=500`,
        content: (path: string) => `${base}/content?${q(path)}`,
        thumbnail: (path: string, size: ThumbnailSize = "small") => `${base}/thumbnail?${q(path)}&size=${size}`,
      };
    },

    /** Authenticated fetch of a file's bytes (supports `Range` via `init.headers`). */
    async download(space: Space, path: string, init: RequestInit = {}): Promise<Response> {
      const url = `${apiBase}/drive/${space}/content?path=${encodeURIComponent(path)}`;
      const response = await authFetch(new Request(url, init));
      if (!response.ok) throw await ApiError.fromResponse(response);
      return response;
    },

    /**
     * Upload in resumable chunks (tus): survives network drops, and with
     * `options.resume` also reloads. Best for anything but small files.
     */
    async uploadResumable(
      space: Space,
      path: string,
      file: Blob,
      options: ResumableOptions = {},
    ): Promise<Entry> {
      try {
        await uploadResumable(
          { fetch: authFetch, apiBase, origin },
          space,
          path,
          file,
          options,
        );
      } catch (e) {
        if (e instanceof UploadError) {
          throw new ApiError(e.status, e.body as Partial<ApiErrorBody> | null, e.message);
        }
        throw e;
      }
      return unwrap(client.GET("/drive/{space}/entry", { params: { path: { space }, query: { path } } }));
    },

    /** Upload a whole file in one request. */
    async upload(space: Space, path: string, data: Blob, overwrite = false): Promise<Entry> {
      const url =
        `${apiBase}/drive/${space}/content?path=${encodeURIComponent(path)}` +
        (overwrite ? "&overwrite=true" : "");
      const response = await authFetch(
        new Request(url, {
          method: "PUT",
          body: data,
          headers: { "content-type": "application/octet-stream" },
        }),
      );
      if (!response.ok) throw await ApiError.fromResponse(response);
      return (await response.json()) as Entry;
    },
  };
}

export type Api = ReturnType<typeof createApi>;
