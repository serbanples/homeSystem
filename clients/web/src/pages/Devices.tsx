import { useCallback, useEffect, useState } from "react";
import type { Session } from "@homesystem/api-client";
import { api, errorMessage } from "../api";
import { ConfirmDialog } from "../components/Dialog";
import { formatDate } from "../lib/paths";
import { navigate } from "../lib/router";
import { PAIR_URL } from "../lib/routes";

/** Where you're signed in; sign out any device. */
export function Devices({ onSignedOut }: { onSignedOut: () => void }) {
  const [sessions, setSessions] = useState<Session[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<Session | null>(null);

  const load = useCallback(async () => {
    try {
      setSessions(await api.unwrap(api.client.GET("/me/sessions")));
    } catch (err) {
      setSessions([]);
      setError(errorMessage(err));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  return (
    <section className="drive">
      <div className="toolbar">
        <h1 className="page-title">Devices</h1>
        <div className="actions">
          <a
            className="button primary"
            href={PAIR_URL}
            onClick={(e) => {
              e.preventDefault();
              navigate(PAIR_URL);
            }}
          >
            Sign in a device
          </a>
        </div>
      </div>
      {error && (
        <p className="error banner" role="alert">
          {error}
        </p>
      )}
      {sessions === null ? (
        <p className="muted pad">Loading…</p>
      ) : (
        <table className="entries">
          <thead>
            <tr>
              <th>Device</th>
              <th className="hide-sm">Signed in</th>
              <th className="hide-sm">Last active</th>
              <th aria-label="Actions" />
            </tr>
          </thead>
          <tbody>
            {sessions.map((s) => (
              <tr key={s.id}>
                <td>
                  <div className="name-cell">
                    <span className="icon" aria-hidden>
                      {s.signInMethod === "pairing" ? "📺" : "💻"}
                    </span>
                    <span>
                      {s.deviceName}
                      {s.current && <span className="badge">This device</span>}
                      <span className="muted small-text">
                        {" "}
                        · {s.signInMethod === "pairing" ? "paired with a code" : "password"}
                      </span>
                    </span>
                  </div>
                </td>
                <td className="muted hide-sm">{formatDate(s.createdAt)}</td>
                <td className="muted hide-sm">{formatDate(s.lastUsedAt)}</td>
                <td className="row-actions always">
                  <button className="button small ghost danger-text" onClick={() => setRevoking(s)}>
                    Sign out
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {revoking && (
        <ConfirmDialog
          title={`Sign out ${revoking.deviceName}?`}
          message={
            revoking.current
              ? "You'll need to sign in again on this device."
              : "It loses access within a few minutes and has to sign in again."
          }
          confirmLabel="Sign out"
          danger
          onClose={() => setRevoking(null)}
          onConfirm={async () => {
            if (revoking.current) {
              await api.logout();
              onSignedOut();
              return;
            }
            await api.unwrap(api.client.DELETE("/me/sessions/{id}", { params: { path: { id: revoking.id } } }));
            await load();
          }}
        />
      )}
    </section>
  );
}
