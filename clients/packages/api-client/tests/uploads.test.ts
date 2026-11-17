import { describe, expect, it } from "vitest";
import {
  ApiError,
  createApi,
  memoryTokenStore,
  uploadResumableWith,
  type ResumeStore,
} from "../src/index";

interface ServerUpload {
  length: number;
  data: number[];
  meta: string;
}

type Fault = "network" | "drop-half" | number;

/** An in-memory tus server with fault injection on PATCH. */
function tusServer() {
  const uploads = new Map<string, ServerUpload>();
  const faults: Fault[] = [];
  const log: string[] = [];
  let next = 1;
  let createStatus = 201;

  const fetch = async (req: Request): Promise<Response> => {
    const url = new URL(req.url);
    log.push(`${req.method} ${url.pathname}`);
    const tus = { "tus-resumable": "1.0.0" };
    if (req.method === "POST") {
      if (createStatus !== 201) {
        return new Response(JSON.stringify({ code: "forbidden", message: "nope" }), {
          status: createStatus,
        });
      }
      const id = `u${next++}`;
      uploads.set(id, {
        length: Number(req.headers.get("upload-length")),
        data: [],
        meta: req.headers.get("upload-metadata") ?? "",
      });
      return new Response(null, {
        status: 201,
        headers: { ...tus, location: `/api/v1/drive/home/uploads/${id}` },
      });
    }
    const id = url.pathname.split("/").pop()!;
    const upload = uploads.get(id);
    if (!upload) return new Response(null, { status: 404 });
    if (req.method === "HEAD") {
      return new Response(null, {
        status: 200,
        headers: {
          ...tus,
          "upload-offset": String(upload.data.length),
          "upload-length": String(upload.length),
        },
      });
    }
    if (req.method === "PATCH") {
      if (Number(req.headers.get("upload-offset")) !== upload.data.length) {
        return new Response(null, { status: 409 });
      }
      const bytes = [...new Uint8Array(await req.arrayBuffer())];
      const fault = faults.shift();
      if (fault === "network") throw new TypeError("fetch failed");
      if (fault === "drop-half") {
        upload.data.push(...bytes.slice(0, Math.floor(bytes.length / 2)));
        throw new TypeError("connection reset");
      }
      if (typeof fault === "number") return new Response(null, { status: fault });
      upload.data.push(...bytes);
      return new Response(null, {
        status: 204,
        headers: { ...tus, "upload-offset": String(upload.data.length) },
      });
    }
    return new Response(null, { status: 405 });
  };
  return {
    uploads,
    faults,
    log,
    fetch,
    failCreate: (status: number) => {
      createStatus = status;
    },
  };
}

const transport = (server: ReturnType<typeof tusServer>) => ({
  fetch: server.fetch,
  apiBase: "http://h/api/v1",
  origin: "http://h",
  sleep: async () => {},
});

const bytes = (n: number) => new Uint8Array(Array.from({ length: n }, (_, i) => i % 256));
const blob = (n: number) => new Blob([bytes(n)]);

function memoryResume(): ResumeStore & { map: Map<string, string> } {
  const map = new Map<string, string>();
  return {
    map,
    get: (k) => map.get(k) ?? null,
    set: (k, v) => void map.set(k, v),
    remove: (k) => void map.delete(k),
  };
}

describe("uploadResumable", () => {
  it("sends the file in chunks and reports progress", async () => {
    const server = tusServer();
    const progress: number[] = [];
    await uploadResumableWith(transport(server), "home", "/Fotos/café.jpg", blob(25), {
      chunkSize: 10,
      onProgress: (sent) => progress.push(sent),
    });
    const upload = server.uploads.get("u1")!;
    expect(upload.data).toEqual([...bytes(25)]);
    expect(progress).toEqual([0, 10, 20, 25]);
    // Metadata values are base64 of UTF-8.
    const path = upload.meta.split(",")[0]?.split(" ")[1] ?? "";
    expect(new TextDecoder().decode(Uint8Array.from(atob(path), (c) => c.charCodeAt(0)))).toBe(
      "/Fotos/café.jpg",
    );
  });

  it("resumes from the server's offset after a dropped connection", async () => {
    const server = tusServer();
    server.faults.push("drop-half", "network", 503);
    await uploadResumableWith(transport(server), "home", "/a.bin", blob(40), { chunkSize: 16 });
    expect(server.uploads.get("u1")!.data).toEqual([...bytes(40)]);
    expect(server.log.filter((l) => l.startsWith("POST"))).toHaveLength(1);
    expect(server.log.filter((l) => l.startsWith("HEAD")).length).toBeGreaterThanOrEqual(3);
  });

  it("continues an earlier upload of the same file via the resume store", async () => {
    const server = tusServer();
    const resume = memoryResume();
    const file = blob(30);
    const controller = new AbortController();
    await expect(
      uploadResumableWith(transport(server), "home", "/b.bin", file, {
        chunkSize: 10,
        resume,
        signal: controller.signal,
        onProgress: (sent) => {
          if (sent === 10) controller.abort();
        },
      }),
    ).rejects.toThrow();
    expect(resume.map.size).toBe(1);

    await uploadResumableWith(transport(server), "home", "/b.bin", file, { chunkSize: 10, resume });
    expect(server.log.filter((l) => l.startsWith("POST"))).toHaveLength(1);
    expect(server.uploads.get("u1")!.data).toEqual([...bytes(30)]);
    expect(resume.map.size).toBe(0);
  });

  it("starts over when the upload expired on the server", async () => {
    const server = tusServer();
    const resume = memoryResume();
    resume.set("home:/c.bin:5::", "http://h/api/v1/drive/home/uploads/gone");
    await uploadResumableWith(transport(server), "home", "/c.bin", blob(5), { resume });
    expect(server.uploads.get("u1")!.data).toEqual([...bytes(5)]);
  });

  it("gives up after the retries", async () => {
    const server = tusServer();
    server.faults.push(500, 500, 500);
    await expect(
      uploadResumableWith(transport(server), "home", "/d.bin", blob(5), { retryDelays: [1, 1] }),
    ).rejects.toThrow(/retries/);
  });

  it("creates empty files without a PATCH", async () => {
    const server = tusServer();
    await uploadResumableWith(transport(server), "home", "/empty", blob(0));
    expect(server.log).toEqual(["POST /api/v1/drive/home/uploads"]);
  });
});

describe("api.uploadResumable", () => {
  it("returns the entry and maps errors to ApiError", async () => {
    const server = tusServer();
    const fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const req = input instanceof Request ? input : new Request(input, init);
      if (new URL(req.url).pathname === "/api/v1/drive/home/entry") {
        return new Response(
          JSON.stringify({ name: "e", path: "/e", kind: "file", size: 3, modifiedAt: "2026-01-01T00:00:00Z" }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      }
      return server.fetch(req);
    };
    const api = createApi({
      baseUrl: "http://h",
      fetch,
      tokens: memoryTokenStore({
        accessToken: "a",
        refreshToken: "r",
        expiresAt: Date.now() + 600_000,
        user: {
          id: "x",
          username: "ana",
          displayName: "Ana",
          role: "member",
          disabled: false,
          createdAt: "2026-01-01T00:00:00Z",
        },
      }),
    });
    const entry = await api.uploadResumable("home", "/e", blob(3));
    expect(entry.size).toBe(3);

    server.failCreate(403);
    const error = await api.uploadResumable("home", "/f", blob(3)).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).code).toBe("forbidden");
  });
});
