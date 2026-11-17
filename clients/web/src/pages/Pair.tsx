import { useState, type FormEvent } from "react";
import type { PairingRequest, User } from "@homesystem/api-client";
import { api, errorMessage } from "../api";
import { formatDate } from "../lib/paths";

type Step =
  | { kind: "enter" }
  | { kind: "confirm"; request: PairingRequest }
  | { kind: "done"; approved: boolean; device: string };

/** Approve a TV or phone that shows a pairing code. */
export function Pair({ user, initialCode }: { user: User; initialCode: string }) {
  const [code, setCode] = useState(initialCode);
  const [step, setStep] = useState<Step>({ kind: "enter" });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function lookUp(e?: FormEvent) {
    e?.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const request = await api.unwrap(
        api.client.GET("/auth/pair/{code}", { params: { path: { code: code.trim() } } }),
      );
      setStep({ kind: "confirm", request });
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  async function decide(request: PairingRequest, approve: boolean) {
    setBusy(true);
    setError(null);
    try {
      const body = { code: request.code };
      await api.unwrap(
        approve ? api.client.POST("/auth/pair/approve", { body }) : api.client.POST("/auth/pair/deny", { body }),
      );
      setStep({ kind: "done", approved: approve, device: request.deviceName });
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="drive narrow">
      <h1 className="page-title">Sign in a device</h1>
      {step.kind === "enter" && (
        <form onSubmit={lookUp} className="stack">
          <p className="muted">Enter the code shown on the TV or phone you want to sign in.</p>
          <label className="field">
            <span>Code</span>
            <input
              className="code-input"
              autoFocus
              autoCapitalize="characters"
              autoComplete="off"
              placeholder="XXXX-XXXX"
              value={code}
              onChange={(e) => setCode(e.target.value)}
            />
          </label>
          <button className="button primary" type="submit" disabled={busy || !code.trim()}>
            Continue
          </button>
        </form>
      )}
      {step.kind === "confirm" && (
        <div className="stack">
          <p>
            Sign in <strong>{step.request.deviceName}</strong> as <strong>{user.displayName}</strong>?
          </p>
          <p className="muted small-text">
            Code {step.request.code}, requested {formatDate(step.request.createdAt)}. Only approve devices you
            have in front of you: the device gets access to your files.
          </p>
          <div className="dialog-actions">
            <button className="button ghost" disabled={busy} onClick={() => void decide(step.request, false)}>
              Deny
            </button>
            <button className="button primary" disabled={busy} onClick={() => void decide(step.request, true)}>
              Approve
            </button>
          </div>
        </div>
      )}
      {step.kind === "done" && (
        <p role="status" className="notice banner">
          {step.approved
            ? `${step.device} is now signed in. You can sign it out any time under Devices.`
            : `${step.device} was not signed in.`}
        </p>
      )}
      {error && (
        <p className="error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
