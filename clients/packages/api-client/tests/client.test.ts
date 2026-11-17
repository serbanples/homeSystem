import { describe, expect, it, vi } from "vitest";
import { ApiError, createApi, memoryTokenStore, type Tokens } from "../src/index";

const user = {
  id: "0195f1c2-e7a8-7c3d-b7d4-a1b2c3d4e5f6",
  username: "ana",
  displayName: "Ana",
  role: "member" as const,
  disabled: false,
  createdAt: "2026-11-16T00:00:00Z",
};

function tokenResponse(n: number) {
  return {
    accessToken: `access-${n}`,
    refreshToken: `refresh-${n}`,
    tokenType: "Bearer",
    expiresIn: 900,
    user,
  };
}

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });

/** A fake server: `/me` accepts only `validToken`; refresh issues the next pair. */
function fakeServer(opts: { validToken: () => string; refreshOk?: boolean }) {
  let issued = 1;
  const calls: { path: string; auth: string | null; body?: string }[] = [];
  const fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const req = input instanceof Request ? input : new Request(input, init);
    const path = new URL(req.url).pathname;
    const body = req.method === "GET" ? undefined : await req.text();
    calls.push({ path, auth: req.headers.get("authorization"), body });
    await new Promise((r) => setTimeout(r, 1));
    switch (path) {
      case "/api/v1/auth/login":
        return json(200, tokenResponse(issued));
      case "/api/v1/auth/refresh":
        if (opts.refreshOk === false) {
          return json(401, { code: "unauthorized", message: "invalid refresh token" });
        }
        issued += 1;
        return json(200, tokenResponse(issued));
      case "/api/v1/me":
        return req.headers.get("authorization") === `Bearer ${opts.validToken()}`
          ? json(200, user)
          : json(401, { code: "unauthorized", message: "token expired", requestId: "r1" });
      case "/api/v1/drive/home/content":
        return req.method === "PUT"
          ? json(201, { name: "a.txt", path: "/a.txt", kind: "file", size: body?.length ?? 0, modifiedAt: "2026-11-16T00:00:00Z" })
          : new Response("file bytes", { status: 200 });
      default:
        return json(404, { code: "not_found", message: "no such route" });
    }
  });
  return { fetch, calls, issuedCount: () => issued };
}

/** Await a promise that must reject with an ApiError. */
async function apiError(promise: Promise<unknown>): Promise<ApiError> {
  const outcome = await promise.then(
    () => null,
    (e: unknown) => e,
  );
  expect(outcome).toBeInstanceOf(ApiError);
  return outcome as ApiError;
}

function loggedInStore(accessToken: string, expiresInMs = 600_000): Tokens {
  return {
    accessToken,
    refreshToken: "refresh-1",
    expiresAt: Date.now() + expiresInMs,
    user,
  };
}

describe("api client", () => {
  it("logs in, stores tokens and sends the bearer token", async () => {
    const server = fakeServer({ validToken: () => "access-1" });
    const tokens = memoryTokenStore();
    const api = createApi({ baseUrl: "http://home", tokens, fetch: server.fetch });

    const me = await api.login("ana", "pw", "test");
    expect(me.username).toBe("ana");
    expect(tokens.get()?.accessToken).toBe("access-1");
    expect(server.calls[0]?.auth).toBeNull(); // login is public

    const { data } = await api.client.GET("/me");
    expect(data?.username).toBe("ana");
    expect(server.calls.at(-1)?.auth).toBe("Bearer access-1");
  });

  it("refreshes once on 401 and retries", async () => {
    const server = fakeServer({ validToken: () => "access-2" });
    const tokens = memoryTokenStore(loggedInStore("access-1"));
    const api = createApi({ baseUrl: "http://home", tokens, fetch: server.fetch });

    const me = await api.unwrap(api.client.GET("/me"));
    expect(me.username).toBe("ana");
    expect(server.calls.map((c) => c.path)).toEqual([
      "/api/v1/me",
      "/api/v1/auth/refresh",
      "/api/v1/me",
    ]);
    expect(tokens.get()?.refreshToken).toBe("refresh-2");
  });

  it("shares a single refresh between concurrent requests", async () => {
    const server = fakeServer({ validToken: () => "access-2" });
    const tokens = memoryTokenStore(loggedInStore("access-1"));
    const api = createApi({ baseUrl: "http://home", tokens, fetch: server.fetch });

    const results = await Promise.all([1, 2, 3, 4, 5].map(() => api.unwrap(api.client.GET("/me"))));
    expect(results).toHaveLength(5);
    const refreshes = server.calls.filter((c) => c.path === "/api/v1/auth/refresh");
    expect(refreshes).toHaveLength(1);
  });

  it("refreshes proactively before the access token expires", async () => {
    const server = fakeServer({ validToken: () => "access-2" });
    const tokens = memoryTokenStore(loggedInStore("access-1", 10_000)); // within 30 s margin
    const api = createApi({ baseUrl: "http://home", tokens, fetch: server.fetch });

    await api.unwrap(api.client.GET("/me"));
    expect(server.calls.map((c) => c.path)).toEqual(["/api/v1/auth/refresh", "/api/v1/me"]);
  });

  it("ends the session when refresh is rejected", async () => {
    const server = fakeServer({ validToken: () => "never", refreshOk: false });
    const tokens = memoryTokenStore(loggedInStore("access-1"));
    const onLogout = vi.fn();
    const api = createApi({ baseUrl: "http://home", tokens, fetch: server.fetch, onLogout });

    const err = await apiError(api.unwrap(api.client.GET("/me")));
    expect(err.code).toBe("unauthorized");
    expect(err.requestId).toBe("r1");
    expect(tokens.get()).toBeNull();
    expect(onLogout).toHaveBeenCalledOnce();
  });

  it("surfaces API errors with code and status", async () => {
    const server = fakeServer({ validToken: () => "access-1" });
    const api = createApi({
      baseUrl: "http://home",
      tokens: memoryTokenStore(loggedInStore("access-1")),
      fetch: server.fetch,
    });
    const err = await apiError(
      api.unwrap(api.client.GET("/users/{id}", { params: { path: { id: user.id } } })),
    );
    expect(err.status).toBe(404);
    expect(err.code).toBe("not_found");
  });

  it("uploads raw bytes and downloads with auth", async () => {
    const server = fakeServer({ validToken: () => "access-1" });
    const api = createApi({
      baseUrl: "http://home",
      tokens: memoryTokenStore(loggedInStore("access-1")),
      fetch: server.fetch,
    });
    const entry = await api.upload("home", "/a.txt", new Blob(["hello"]));
    expect(entry.size).toBe(5);
    const put = server.calls.at(-1);
    expect(put?.auth).toBe("Bearer access-1");
    expect(put?.body).toBe("hello");

    const res = await api.download("home", "/a.txt");
    expect(await res.text()).toBe("file bytes");
  });

  it("logout clears tokens even if the server is unreachable", async () => {
    const tokens = memoryTokenStore(loggedInStore("access-1"));
    const onLogout = vi.fn();
    const api = createApi({
      baseUrl: "http://home",
      tokens,
      onLogout,
      fetch: vi.fn(async () => {
        throw new TypeError("network down");
      }),
    });
    await api.logout().catch(() => undefined);
    expect(tokens.get()).toBeNull();
    expect(onLogout).toHaveBeenCalledOnce();
  });
});

describe("pairDevice", () => {
  function pairingServer(answers: ("pending" | "approved" | "denied")[]) {
    const polls: string[] = [];
    const fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
      const req = input instanceof Request ? input : new Request(input, init);
      const path = new URL(req.url).pathname;
      expect(req.headers.get("authorization")).toBeNull();
      if (path === "/api/v1/auth/pair/start") {
        return json(200, {
          code: "ABCD-EFGH",
          verificationPath: "/pair",
          pairingId: "id.secret",
          expiresIn: 600,
          interval: 2,
        });
      }
      if (path === "/api/v1/auth/pair/poll") {
        polls.push(((await req.json()) as { pairingId: string }).pairingId);
        const status = answers.shift() ?? "pending";
        return json(200, status === "approved" ? { status, tokens: tokenResponse(7) } : { status });
      }
      return json(404, { code: "not_found", message: "no" });
    };
    return { fetch, polls };
  }

  it("shows the code, waits, and stores the tokens", async () => {
    const server = pairingServer(["pending", "pending", "approved"]);
    const tokens = memoryTokenStore();
    const api = createApi({ baseUrl: "http://h", fetch: server.fetch, tokens });
    const waits: number[] = [];
    let shown = "";
    const user = await api.pairDevice("TV", {
      onCode: (s) => (shown = s.code),
      sleep: async (ms) => void waits.push(ms),
    });
    expect(shown).toBe("ABCD-EFGH");
    expect(user.username).toBe("ana");
    expect(tokens.get()?.accessToken).toBe("access-7");
    expect(server.polls).toEqual(["id.secret", "id.secret", "id.secret"]);
    expect(waits).toEqual([2000, 2000, 2000]);
  });

  it("throws when denied", async () => {
    const server = pairingServer(["denied"]);
    const api = createApi({ baseUrl: "http://h", fetch: server.fetch, tokens: memoryTokenStore() });
    const error = await apiError(api.pairDevice("TV", { onCode: () => {}, sleep: async () => {} }));
    expect(error.code).toBe("forbidden");
  });
});
