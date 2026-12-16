import { useState, type FormEvent } from "react";
import { api } from "../api";
import { LanguagePicker } from "../localization";
import type { LoginSession } from "../types";

export default function LoginPanel({
  onAuthenticated,
}: {
  onAuthenticated: (session: LoginSession) => void;
}) {
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [setupMode, setSetupMode] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  async function submit(event: FormEvent) {
    event.preventDefault();
    setBusy(true);
    setMessage("");
    try {
      if (setupMode) {
        await api.bootstrapOwner(username, password);
        setSetupMode(false);
        setMessage("Owner account created. Sign in to continue.");
        setPassword("");
      } else {
        onAuthenticated(await api.login(username, password));
      }
    } catch (error) {
      const text =
        typeof error === "string"
          ? error
          : error instanceof Error
            ? error.message
            : "Authentication failed.";
      setMessage(text);
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="login-shell">
      <div className="login-orbit login-orbit-one" />
      <div className="login-orbit login-orbit-two" />
      <section className="login-card">
        <div className="brand-lockup mb-12">
          <div className="brand-mark">w</div>
          <div>
            <p className="text-lg font-semibold tracking-tight">wabi</p>
            <p className="text-[10px] uppercase tracking-[0.22em] text-slate-400">
              private by design
            </p>
          </div>
          <LanguagePicker className="login-language-picker" />
        </div>
        <p className="eyebrow">{setupMode ? "FIRST-TIME SETUP" : "LOCAL WORKSPACE"}</p>
        <h1 className="mt-2 text-3xl font-semibold tracking-tight">
          {setupMode ? "Create your owner account" : "Welcome back"}
        </h1>
        <p className="mt-2 text-sm leading-6 text-slate-500">
          {setupMode
            ? "This one-time setup is available only while the local user store is empty."
            : "Sign in to unlock your encrypted client workspace."}
        </p>
        <form className="mt-8 space-y-4" onSubmit={submit}>
          <label className="field-label">
            Username
            <input
              autoComplete="username"
              autoFocus
              className="field-input"
              maxLength={128}
              required
              value={username}
              onChange={(event) => setUsername(event.target.value)}
            />
          </label>
          <label className="field-label">
            Master account password
            <input
              autoComplete={setupMode ? "new-password" : "current-password"}
              className="field-input"
              required
              type="password"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </label>
          {message && <p className="error-banner">{message}</p>}
          <button className="button-primary w-full justify-center py-3" disabled={busy}>
            {busy
              ? "Please wait…"
              : setupMode
                ? "Create owner account"
                : "Unlock workspace"}
          </button>
        </form>
        <button
          className="mt-5 w-full text-center text-xs text-slate-500 transition hover:text-jade-500"
          onClick={() => {
            setSetupMode((current) => !current);
            setMessage("");
          }}
          type="button"
        >
          {setupMode ? "Return to sign in" : "First time here? Set up the owner account"}
        </button>
        <button
          className="mt-3 w-full rounded-lg border border-slate-200 py-3 text-sm font-medium text-slate-600 transition hover:border-jade-500 hover:text-jade-600"
          onClick={() => {
            onAuthenticated({
              user_id: "00000000-0000-4000-8000-000000000001",
              username: "demo",
              permissions_bitmask: -1,
              session_token: "demo-session",
            });
          }}
          type="button"
        >
          Skip sign-in · Explore demo
        </button>
        <div className="mt-10 flex items-center justify-center gap-2 text-[11px] text-slate-400">
          <span className="secure-dot" />
          Offline-first · Encrypted local storage
        </div>
      </section>
    </main>
  );
}
