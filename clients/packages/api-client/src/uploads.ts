/**
 * Resumable uploads over tus 1.0 (`/drive/{space}/uploads`).
 *
 * The file goes up in chunks (one PATCH each). After a network error, a 5xx or a
 * 409 (another request still holds the upload), the client waits, asks the
 * server how much it has (HEAD) and continues from there. With a
 * {@link ResumeStore} the upload URL survives page reloads and app restarts, so a
 * later call for the same file picks up where the last one stopped.
 */

export const TUS_VERSION = "1.0.0";

/** Remembers upload URLs by file fingerprint, e.g. in `localStorage`. */
export interface ResumeStore {
  get(fingerprint: string): string | null;
  set(fingerprint: string, url: string): void;
  remove(fingerprint: string): void;
}

export function storageResumeStore(storage: Storage, prefix = "homesystem.upload."): ResumeStore {
  return {
    get: (fp) => {
      try {
        return storage.getItem(prefix + fp);
      } catch {
        return null;
      }
    },
    set: (fp, url) => {
      try {
        storage.setItem(prefix + fp, url);
      } catch {
        // Not persisted: the upload still works, it just can't resume after a reload.
      }
    },
    remove: (fp) => {
      try {
        storage.removeItem(prefix + fp);
      } catch {
        // ignore
      }
    },
  };
}

export interface ResumableOptions {
  /** Replace an existing file at the destination. */
  overwrite?: boolean;
  /** Bytes per PATCH (default 8 MiB). */
  chunkSize?: number;
  /** Called after each stored chunk with bytes stored so far and the total. */
  onProgress?: (sent: number, total: number) => void;
  /** Stops the upload (it stays resumable until it expires on the server). */
  signal?: AbortSignal;
  /** Persist upload URLs so an interrupted upload can resume later. */
  resume?: ResumeStore;
  /** Waits (ms) between retries; the upload fails after the last one. */
  retryDelays?: number[];
}

export interface UploadTransport {
  /** Authenticated fetch (adds the token, refreshes on 401). */
  fetch(request: Request): Promise<Response>;
  /** `https://host/api/v1` or `/api/v1`. */
  apiBase: string;
  /** Origin to resolve relative `Location` headers against ("" = same origin). */
  origin: string;
  sleep?: (ms: number) => Promise<void>;
}

/** An HTTP failure during an upload that should not be retried. */
export class UploadError extends Error {
  readonly status: number;
  readonly body: unknown;
  constructor(status: number, body: unknown, message: string) {
    super(message);
    this.name = "UploadError";
    this.status = status;
    this.body = body;
  }
}

const DEFAULT_CHUNK = 8 * 1024 * 1024;
const DEFAULT_RETRIES = [500, 1000, 3000, 5000, 10000, 20000];

function encodeMetadata(values: Record<string, string>): string {
  const b64 = (s: string) => {
    const bytes = new TextEncoder().encode(s);
    let bin = "";
    for (const b of bytes) bin += String.fromCharCode(b);
    return btoa(bin);
  };
  return Object.entries(values)
    .map(([k, v]) => `${k} ${b64(v)}`)
    .join(",");
}

/** Identifies "the same upload" across attempts. */
export function fingerprint(space: string, path: string, file: Blob): string {
  const f = file as Partial<File>;
  return [space, path, file.size, f.name ?? "", f.lastModified ?? ""].join(":");
}

function retryable(status: number): boolean {
  return status === 0 || status === 409 || status === 423 || status === 429 || status >= 500;
}

async function errorFrom(response: Response): Promise<UploadError> {
  let body: unknown = null;
  try {
    body = await response.json();
  } catch {
    // not JSON
  }
  const message =
    (body as { message?: string } | null)?.message ?? `upload failed with status ${response.status}`;
  return new UploadError(response.status, body, message);
}

/**
 * Upload `file` to `path` in `space`, resuming across failures. Resolves when the
 * file is complete on the server.
 */
export async function uploadResumable(
  transport: UploadTransport,
  space: string,
  path: string,
  file: Blob,
  options: ResumableOptions = {},
): Promise<void> {
  const chunkSize = Math.max(1, options.chunkSize ?? DEFAULT_CHUNK);
  const delays = options.retryDelays ?? DEFAULT_RETRIES;
  const sleep = transport.sleep ?? ((ms: number) => new Promise((r) => setTimeout(r, ms)));
  const signal = options.signal;
  const fp = fingerprint(space, path, file);
  const total = file.size;

  const tusHeaders = (extra: Record<string, string> = {}) => ({ "tus-resumable": TUS_VERSION, ...extra });
  const send = (url: string, init: RequestInit) =>
    transport.fetch(new Request(url, { ...init, signal }));
  const absolute = (location: string) =>
    /^https?:\/\//.test(location) ? location : `${transport.origin}${location}`;

  async function create(): Promise<string> {
    const metadata: Record<string, string> = { path };
    if (options.overwrite) metadata.overwrite = "true";
    const response = await send(`${transport.apiBase}/drive/${space}/uploads`, {
      method: "POST",
      headers: tusHeaders({
        "upload-length": String(total),
        "upload-metadata": encodeMetadata(metadata),
      }),
    });
    const location = response.headers.get("location");
    if (response.status !== 201 || !location) throw await errorFrom(response);
    const url = absolute(location);
    options.resume?.set(fp, url);
    return url;
  }

  /** The server's offset for `url`, or null if the upload is gone. */
  async function offsetOf(url: string): Promise<number | null> {
    const response = await send(url, { method: "HEAD", headers: tusHeaders() });
    if (response.status === 404 || response.status === 410) return null;
    if (!response.ok) throw await errorFrom(response);
    const length = Number(response.headers.get("upload-length"));
    if (length !== total) return null; // a different file under the same fingerprint
    return Number(response.headers.get("upload-offset"));
  }

  let url: string | null = options.resume?.get(fp) ?? null;
  let offset = 0;
  if (url) {
    try {
      const known = await offsetOf(url);
      if (known === null) url = null;
      else offset = known;
    } catch (e) {
      if (signal?.aborted) throw e;
      url = null;
    }
  }
  if (!url) url = await create();
  options.onProgress?.(offset, total);

  let failures = 0;
  // A zero-byte upload is complete as soon as it's created.
  while (offset < total) {
    signal?.throwIfAborted();
    const end = Math.min(offset + chunkSize, total);
    let status = 0;
    try {
      const response = await send(url, {
        method: "PATCH",
        headers: tusHeaders({
          "upload-offset": String(offset),
          "content-type": "application/offset+octet-stream",
        }),
        body: file.slice(offset, end),
      });
      status = response.status;
      if (response.status === 204) {
        offset = Number(response.headers.get("upload-offset") ?? end);
        failures = 0;
        options.onProgress?.(offset, total);
        continue;
      }
      if (response.status === 404 || response.status === 410) {
        // Expired or cancelled on the server: start over.
        options.resume?.remove(fp);
        url = await create();
        offset = 0;
        continue;
      }
      if (!retryable(response.status)) throw await errorFrom(response);
    } catch (e) {
      if (signal?.aborted || e instanceof UploadError) throw e;
      // Network error: retry below.
    }
    if (failures >= delays.length) {
      throw new UploadError(status, null, "upload failed after several retries");
    }
    await sleep(delays[failures] ?? 0);
    failures += 1;
    try {
      const known = await offsetOf(url);
      if (known === null) {
        options.resume?.remove(fp);
        url = await create();
        offset = 0;
      } else {
        offset = known;
      }
    } catch (e) {
      if (signal?.aborted) throw e;
      // Still offline: the next PATCH fails fast and we wait longer.
    }
  }
  options.resume?.remove(fp);
}
