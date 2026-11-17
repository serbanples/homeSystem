import { useEffect, useState, type MouseEvent } from "react";
import type { Entry, SharedItem } from "@homesystem/api-client";
import { api } from "../api";
import { hasThumbnail, iconFor, UrlThumb } from "../components/Thumb";
import { breadcrumbs, formatDate, formatSize, parentPath } from "../lib/paths";
import { navigate } from "../lib/router";
import { shareUrl } from "../lib/routes";

type State =
  | { kind: "loading" }
  | { kind: "gone" }
  | { kind: "error"; message: string }
  | { kind: "ready"; item: SharedItem; entries: Entry[] | null };

/** What someone who received a share link sees. No account needed. */
export function PublicShare({ token, path }: { token: string; path: string }) {
  const urls = api.publicUrls(token);
  const [state, setState] = useState<State>({ kind: "loading" });

  useEffect(() => {
    let cancelled = false;
    (async () => {
      const info = await fetch(urls.info);
      if (info.status === 404) return setState({ kind: "gone" });
      if (!info.ok) return setState({ kind: "error", message: `The server answered ${info.status}` });
      const item = (await info.json()) as SharedItem;
      let entries: Entry[] | null = null;
      if (item.kind === "folder") {
        const list = await fetch(urls.entries(path));
        if (list.status === 404) return setState({ kind: "gone" });
        entries = ((await list.json()) as { items: Entry[] }).items;
      }
      if (!cancelled) setState({ kind: "ready", item, entries });
    })().catch(() => !cancelled && setState({ kind: "error", message: "Can't reach the server" }));
    return () => {
      cancelled = true;
    };
    // `urls` is derived from `token`.
  }, [token, path]);

  const go = (to: string) => (e: MouseEvent) => {
    e.preventDefault();
    navigate(to);
  };

  return (
    <div className="shell">
      <header className="topbar">
        <div className="brand">
          <img src="/favicon.svg" alt="" width={28} height={28} />
          <span>homeSystem</span>
        </div>
      </header>
      <main>
        <section className="drive">
          {state.kind === "loading" && <p className="muted pad">Loading…</p>}
          {state.kind === "gone" && (
            <div className="empty">
              <p>This link doesn't work anymore.</p>
              <p className="muted">It may have expired or been revoked. Ask the person who sent it for a new one.</p>
            </div>
          )}
          {state.kind === "error" && (
            <p className="error banner" role="alert">
              {state.message}
            </p>
          )}
          {state.kind === "ready" && state.item.kind === "file" && (
            <div className="shared-file">
              {hasThumbnail(state.item.mimeType) && (
                <img className="preview" src={urls.thumbnail("/", "large")} alt="" />
              )}
              <h1 className="page-title">{state.item.name}</h1>
              <p className="muted">
                {formatSize(state.item.size)}
                {state.item.expiresAt && ` · link expires ${formatDate(state.item.expiresAt)}`}
              </p>
              <a className="button primary" href={urls.content("/")} download={state.item.name}>
                Download
              </a>
            </div>
          )}
          {state.kind === "ready" && state.item.kind === "folder" && (
            <>
              <div className="toolbar">
                <nav className="crumbs" aria-label="Folder path">
                  {breadcrumbs(path, state.item.name).map((c, i, all) => (
                    <span key={c.path}>
                      {i > 0 && <span className="sep">/</span>}
                      {i === all.length - 1 ? (
                        <strong>{c.name}</strong>
                      ) : (
                        <a href={shareUrl(token, c.path)} onClick={go(shareUrl(token, c.path))}>
                          {c.name}
                        </a>
                      )}
                    </span>
                  ))}
                </nav>
                {state.item.expiresAt && (
                  <span className="muted small-text">Link expires {formatDate(state.item.expiresAt)}</span>
                )}
              </div>
              {state.entries && state.entries.length === 0 ? (
                <div className="empty">
                  <p>This folder is empty.</p>
                </div>
              ) : (
                <table className="entries">
                  <thead>
                    <tr>
                      <th>Name</th>
                      <th className="num">Size</th>
                      <th className="hide-sm">Modified</th>
                    </tr>
                  </thead>
                  <tbody>
                    {path !== "/" && (
                      <tr>
                        <td colSpan={3}>
                          <a href={shareUrl(token, parentPath(path))} onClick={go(shareUrl(token, parentPath(path)))}>
                            ↩ Up
                          </a>
                        </td>
                      </tr>
                    )}
                    {state.entries?.map((entry) => (
                      <tr key={entry.path}>
                        <td>
                          <div className="name-cell">
                            {entry.kind === "file" && hasThumbnail(entry.mimeType) ? (
                              <UrlThumb src={urls.thumbnail(entry.path)} icon={iconFor(entry.mimeType)} />
                            ) : (
                              <span className="icon" aria-hidden>
                                {iconFor(entry.mimeType, entry.kind === "folder")}
                              </span>
                            )}
                            {entry.kind === "folder" ? (
                              <a href={shareUrl(token, entry.path)} onClick={go(shareUrl(token, entry.path))}>
                                {entry.name}
                              </a>
                            ) : (
                              <a href={urls.content(entry.path)} download={entry.name}>
                                {entry.name}
                              </a>
                            )}
                          </div>
                        </td>
                        <td className="num muted">{entry.kind === "file" ? formatSize(entry.size) : "—"}</td>
                        <td className="muted hide-sm">{formatDate(entry.modifiedAt)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </>
          )}
        </section>
      </main>
    </div>
  );
}
