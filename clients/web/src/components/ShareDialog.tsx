import { useEffect, useRef, useState } from "react";
import type { Entry, ShareLink, Space } from "@homesystem/api-client";
import { api, errorMessage } from "../api";

const EXPIRY_OPTIONS: { label: string; hours?: number }[] = [
  { label: "1 day", hours: 24 },
  { label: "7 days", hours: 24 * 7 },
  { label: "30 days", hours: 24 * 30 },
  { label: "Never" },
];

/** Absolute URL for a share link path (`/s/<token>`). */
export function absoluteLink(link: ShareLink): string {
  return `${window.location.origin}${link.url}`;
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Create a public link for an entry and show it for copying. */
export function ShareDialog({ space, entry, onClose }: { space: Space; entry: Entry; onClose: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const [expiry, setExpiry] = useState(1);
  const [link, setLink] = useState<ShareLink | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    ref.current?.showModal();
  }, []);

  async function create() {
    setBusy(true);
    setError(null);
    try {
      const hours = EXPIRY_OPTIONS[expiry]?.hours;
      setLink(
        await api.unwrap(
          api.client.POST("/drive/{space}/shares", {
            params: { path: { space } },
            body: { path: entry.path, expiresInHours: hours },
          }),
        ),
      );
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <dialog ref={ref} className="dialog" onClose={onClose} aria-labelledby="share-title">
      <h2 id="share-title">Share {entry.name}</h2>
      {!link ? (
        <>
          <p className="muted">
            Anyone with the link can {entry.kind === "folder" ? "browse and download this folder" : "download this file"}, without an account.
          </p>
          <label className="field">
            <span>Link expires after</span>
            <select value={expiry} onChange={(e) => setExpiry(Number(e.target.value))}>
              {EXPIRY_OPTIONS.map((o, i) => (
                <option key={o.label} value={i}>
                  {o.label}
                </option>
              ))}
            </select>
          </label>
        </>
      ) : (
        <label className="field">
          <span>Link</span>
          <input readOnly value={absoluteLink(link)} onFocus={(e) => e.target.select()} aria-label="Share link" />
        </label>
      )}
      {error && <p className="error" role="alert">{error}</p>}
      <div className="dialog-actions">
        <button type="button" className="button ghost" onClick={onClose}>
          {link ? "Done" : "Cancel"}
        </button>
        {!link ? (
          <button type="button" className="button primary" onClick={() => void create()} disabled={busy}>
            Create link
          </button>
        ) : (
          <button
            type="button"
            className="button primary"
            onClick={() => void copyText(absoluteLink(link)).then(setCopied)}
          >
            {copied ? "Copied" : "Copy link"}
          </button>
        )}
      </div>
    </dialog>
  );
}
