import { useCallback, useEffect, useState } from "react";
import type { ShareLink } from "@homesystem/api-client";
import { api, errorMessage } from "../api";
import { ConfirmDialog } from "../components/Dialog";
import { absoluteLink, copyText } from "../components/ShareDialog";
import { iconFor } from "../components/Thumb";
import { formatDate } from "../lib/paths";

/** Share links you created: copy or revoke. */
export function Links() {
  const [links, setLinks] = useState<ShareLink[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<ShareLink | null>(null);

  const load = useCallback(async () => {
    try {
      const all: ShareLink[] = [];
      let cursor: string | undefined;
      do {
        const page = await api.unwrap(api.client.GET("/drive/shares", { params: { query: { cursor, limit: 500 } } }));
        all.push(...page.items);
        cursor = page.nextCursor;
      } while (cursor);
      setLinks(all);
    } catch (err) {
      setLinks([]);
      setError(errorMessage(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const now = Date.now();
  return (
    <section className="drive">
      <div className="toolbar">
        <h1 className="page-title">Shared links</h1>
      </div>
      {error && (
        <p className="error banner" role="alert">
          {error}
        </p>
      )}
      {links === null ? (
        <p className="muted pad">Loading…</p>
      ) : links.length === 0 && !error ? (
        <div className="empty">
          <p>You haven't shared anything yet.</p>
          <p className="muted">Use Share on a file or folder to create a link anyone can open.</p>
        </div>
      ) : (
        <table className="entries">
          <thead>
            <tr>
              <th>Item</th>
              <th className="hide-sm">Expires</th>
              <th aria-label="Actions" />
            </tr>
          </thead>
          <tbody>
            {links.map((link) => {
              const expired = !!link.expiresAt && Date.parse(link.expiresAt) <= now;
              return (
                <tr key={link.id}>
                  <td>
                    <div className="name-cell">
                      <span className="icon" aria-hidden>
                        {iconFor(undefined, link.kind === "folder")}
                      </span>
                      <span>
                        {link.path}
                        <span className="muted small-text"> · {link.space === "home" ? "My files" : "Shared"}</span>
                      </span>
                    </div>
                  </td>
                  <td className="muted hide-sm">
                    {expired ? "Expired" : link.expiresAt ? formatDate(link.expiresAt) : "Never"}
                  </td>
                  <td className="row-actions always">
                    {!expired && (
                      <button
                        className="button small ghost"
                        onClick={() =>
                          void copyText(absoluteLink(link)).then((ok) => setCopied(ok ? link.id : null))
                        }
                      >
                        {copied === link.id ? "Copied" : "Copy link"}
                      </button>
                    )}
                    <button className="button small ghost danger-text" onClick={() => setRevoking(link)}>
                      {expired ? "Remove" : "Revoke"}
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {revoking && (
        <ConfirmDialog
          title="Revoke this link?"
          message={`${revoking.path} will no longer be reachable through it.`}
          confirmLabel="Revoke"
          danger
          onClose={() => setRevoking(null)}
          onConfirm={async () => {
            await api.unwrap(api.client.DELETE("/drive/shares/{id}", { params: { path: { id: revoking.id } } }));
            await load();
          }}
        />
      )}
    </section>
  );
}
