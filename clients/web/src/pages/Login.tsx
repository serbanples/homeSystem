import { useState, type FormEvent } from "react";
import type { User } from "@homesystem/api-client";
import { api, errorMessage } from "../api";
import { PairWithCode } from "../components/PairWithCode";

export function Login({ onLogin }: { onLogin: (user: User) => void }) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [withCode, setWithCode] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      onLogin(await api.login(username, password, browserName()));
    } catch (err) {
      setError(errorMessage(err));
      setBusy(false);
    }
  }

  const brand = (
    <div className="brand">
      <img src="/favicon.svg" alt="" width={36} height={36} />
      <h1>homeSystem</h1>
    </div>
  );

  if (withCode) {
    return (
      <main className="login">
        <div className="card login-card">
          {brand}
          <PairWithCode deviceName={browserName()} onLogin={onLogin} onCancel={() => setWithCode(false)} />
        </div>
      </main>
    );
  }

  return (
    <main className="login">
      <form className="card login-card" onSubmit={submit}>
        {brand}
        <label className="field">
          <span>Username</span>
          <input
            name="username"
            autoComplete="username"
            autoCapitalize="none"
            autoFocus
            required
            value={username}
            onChange={(e) => setUsername(e.target.value)}
          />
        </label>
        <label className="field">
          <span>Password</span>
          <input
            name="password"
            type="password"
            autoComplete="current-password"
            required
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        </label>
        {error && (
          <p className="error" role="alert">
            {error}
          </p>
        )}
        <button className="button primary wide" type="submit" disabled={busy}>
          {busy ? "Signing in…" : "Sign in"}
        </button>
        <button type="button" className="button ghost wide" onClick={() => setWithCode(true)}>
          Sign in with a code
        </button>
      </form>
    </main>
  );
}

/** A friendly device name for the session list, e.g. "Firefox on macOS". */
function browserName(): string {
  const ua = navigator.userAgent;
  const browser = /Edg\//.test(ua)
    ? "Edge"
    : /Firefox\//.test(ua)
      ? "Firefox"
      : /Chrome\//.test(ua)
        ? "Chrome"
        : /Safari\//.test(ua)
          ? "Safari"
          : "Browser";
  const os = /Android/.test(ua)
    ? "Android"
    : /iPhone|iPad/.test(ua)
      ? "iOS"
      : /Mac OS X/.test(ua)
        ? "macOS"
        : /Windows/.test(ua)
          ? "Windows"
          : /Linux/.test(ua)
            ? "Linux"
            : "";
  return os ? `${browser} on ${os}` : browser;
}
