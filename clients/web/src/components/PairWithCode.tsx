import { useEffect, useState } from "react";
import { ApiError, type PairStartResponse, type User } from "@homesystem/api-client";
import { api, errorMessage } from "../api";
import { QrCode } from "./QrCode";

type State =
  | { kind: "starting" }
  | { kind: "waiting"; start: PairStartResponse; expiresAt: number }
  | { kind: "failed"; message: string };

/** Sign this browser in by approving a code from another signed-in device. */
export function PairWithCode({
  deviceName,
  onLogin,
  onCancel,
}: {
  deviceName: string;
  onLogin: (user: User) => void;
  onCancel: () => void;
}) {
  const [state, setState] = useState<State>({ kind: "starting" });
  const [attempt, setAttempt] = useState(0);
  const [now, setNow] = useState(Date.now());

  useEffect(() => {
    const controller = new AbortController();
    setState({ kind: "starting" });
    api
      .pairDevice(deviceName, {
        signal: controller.signal,
        onCode: (start) => setState({ kind: "waiting", start, expiresAt: Date.now() + start.expiresIn * 1000 }),
      })
      .then(onLogin)
      .catch((err: unknown) => {
        if (controller.signal.aborted) return;
        const message =
          err instanceof ApiError && err.code === "forbidden"
            ? "The request was denied."
            : err instanceof ApiError && err.code === "not_found"
              ? "The code expired."
              : errorMessage(err);
        setState({ kind: "failed", message });
      });
    return () => controller.abort();
  }, [attempt, deviceName, onLogin]);

  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);

  const approveUrl =
    state.kind === "waiting"
      ? `${window.location.origin}${state.start.verificationPath}?code=${encodeURIComponent(state.start.code)}`
      : "";
  const remaining = state.kind === "waiting" ? Math.max(0, Math.round((state.expiresAt - now) / 1000)) : 0;

  return (
    <div className="pair">
      {state.kind === "starting" && <p className="muted">Getting a code…</p>}
      {state.kind === "waiting" && (
        <>
          <p>On a phone or computer where you're signed in, scan this or open</p>
          <p>
            <strong>{window.location.host}/pair</strong> and enter
          </p>
          <p className="pair-code" aria-label="Pairing code">
            {state.start.code}
          </p>
          <QrCode value={approveUrl} label="QR code to approve this device" />
          <p className="muted small-text">
            Waiting for approval… code expires in {Math.floor(remaining / 60)}:{String(remaining % 60).padStart(2, "0")}
          </p>
        </>
      )}
      {state.kind === "failed" && (
        <>
          <p className="error" role="alert">
            {state.message}
          </p>
          <button className="button primary wide" onClick={() => setAttempt((a) => a + 1)}>
            Get a new code
          </button>
        </>
      )}
      <button type="button" className="button ghost wide" onClick={onCancel}>
        Use username and password
      </button>
    </div>
  );
}
