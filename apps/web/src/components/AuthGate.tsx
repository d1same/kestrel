import React, { useState } from 'react';
import { Lock, Eye, EyeOff, ShieldCheck, CheckCircle2 } from 'lucide-react';
import {
  api,
  ApiError,
  getTrusted2faToken,
  setAuthToken,
  setTrusted2faToken,
} from '../lib/api';

interface AuthGateProps {
  initialized: boolean;
  publicUrl?: string | null;
  onAuthenticated: (
    username: string,
    ephemeral: boolean,
    enrollToken?: string | null,
    publicUrl?: string | null
  ) => void;
}

export const AuthGate: React.FC<AuthGateProps> = ({
  initialized,
  publicUrl,
  onAuthenticated,
}) => {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [totpCode, setTotpCode] = useState('');
  const [totpRequired, setTotpRequired] = useState(false);
  const [showPass, setShowPass] = useState(false);
  const [rememberComputer, setRememberComputer] = useState(true);
  const [trust2fa, setTrust2fa] = useState(true);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    const ephemeral = !rememberComputer;
    const savedTrustToken = rememberComputer ? getTrusted2faToken() : null;
    try {
      const res = initialized
        ? await api.login(
            username,
            password,
            ephemeral,
            totpRequired ? totpCode : undefined,
            rememberComputer && trust2fa,
            savedTrustToken
          )
        : await api.setupAdmin(username, password, ephemeral);
      setAuthToken(res.token, res.ephemeral);
      if (res.device_trust_token) {
        setTrusted2faToken(res.device_trust_token);
      } else if (!rememberComputer || !trust2fa) {
        setTrusted2faToken(null);
      }
      onAuthenticated(res.username, res.ephemeral, res.enroll_token, res.public_url ?? publicUrl);
    } catch (err) {
      if (err instanceof ApiError && err.totpRequired) {
        if (savedTrustToken && !totpRequired) {
          setTrusted2faToken(null);
        }
        setTotpRequired(true);
        setError(totpCode ? 'Invalid 6-digit authenticator code' : 'Enter your 6-digit authenticator code');
      } else {
        setError(err instanceof Error ? err.message : 'Authentication failed');
      }
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex items-center justify-center p-4">
      <div className="w-full max-w-[400px] bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-6 shadow-sm">
        <div className="flex items-center gap-2.5 mb-5 pb-4 border-b border-[var(--k-border)]">
          <img src="/icon-192.png" alt="Kestrel" className="w-8 h-8 rounded-lg" />
          <div>
            <h1 className="text-base font-semibold tracking-tight leading-tight">Kestrel</h1>
            <p className="text-xs text-[var(--k-text-muted)]">Private Remote Access</p>
          </div>
        </div>

        {!initialized && (
          <div className="mb-4 p-3 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs text-[var(--k-text-muted)]">
            <strong className="block text-[var(--k-text)] mb-0.5">Create Admin Account</strong>
            Set up your username and password to secure this Kestrel server.
          </div>
        )}

        {error && (
          <div className="mb-4 p-2.5 rounded-lg bg-red-500/10 border border-red-500/25 text-xs text-red-400">
            {error}
          </div>
        )}

        <form onSubmit={handleSubmit} className="space-y-3.5">
          <div>
            <label
              htmlFor="kestrel-username"
              className="block text-xs font-medium text-[var(--k-text-muted)] mb-1"
            >
              Username
            </label>
            <input
              id="kestrel-username"
              name="username"
              type="text"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              required
              autoFocus
              placeholder="Enter username"
              autoComplete="username"
              className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-sm text-[var(--k-text)] placeholder:text-[var(--k-text-subtle)] focus:outline-none focus:border-[var(--k-text-muted)]"
            />
          </div>

          <div>
            <label
              htmlFor="kestrel-password"
              className="block text-xs font-medium text-[var(--k-text-muted)] mb-1"
            >
              Password
            </label>
            <div className="relative">
              <input
                id="kestrel-password"
                name="password"
                type={showPass ? 'text' : 'password'}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                required
                minLength={8}
                placeholder="Minimum 8 characters"
                autoComplete={initialized ? 'current-password' : 'new-password'}
                className="w-full px-3 py-2 pr-9 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-sm text-[var(--k-text)] focus:outline-none focus:border-[var(--k-text-muted)]"
              />
              <button
                type="button"
                onClick={() => setShowPass((v) => !v)}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-[var(--k-text-subtle)] hover:text-[var(--k-text)]"
                aria-label="Toggle password visibility"
              >
                {showPass ? <EyeOff className="w-4 h-4" /> : <Eye className="w-4 h-4" />}
              </button>
            </div>
          </div>

          {totpRequired && (
            <div>
              <label
                htmlFor="kestrel-totp"
                className="block text-xs font-medium text-[var(--k-text-muted)] mb-1"
              >
                Authenticator 2FA Code
              </label>
              <input
                id="kestrel-totp"
                name="otp"
                type="text"
                inputMode="numeric"
                autoComplete="one-time-code"
                value={totpCode}
                onChange={(e) => setTotpCode(e.target.value)}
                placeholder="6-digit code"
                autoFocus
                maxLength={6}
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-emerald-500/40 font-mono text-sm tracking-widest text-center text-[var(--k-text)] focus:outline-none focus:border-emerald-500"
              />
            </div>
          )}

          <div className="space-y-2 pt-0.5">
            <label className="flex items-start gap-2.5 p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] cursor-pointer">
              <input
                type="checkbox"
                checked={rememberComputer}
                onChange={(e) => {
                  const next = e.target.checked;
                  setRememberComputer(next);
                  if (!next) setTrust2fa(false);
                }}
                className="mt-0.5 accent-emerald-500"
              />
              <div className="text-xs leading-snug">
                <span className="text-[var(--k-text)] font-medium flex items-center gap-1.5">
                  <CheckCircle2 className="w-3.5 h-3.5 text-emerald-500" />
                  Keep me signed in on this computer (90 days)
                </span>
                <span className="text-[var(--k-text-muted)] block mt-0.5 text-[11px]">
                  Stays signed in across restarts &amp; updates. Uncheck on a shared PC.
                </span>
              </div>
            </label>

            {initialized && rememberComputer && (
              <label className="flex items-start gap-2.5 p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] cursor-pointer">
                <input
                  type="checkbox"
                  checked={trust2fa}
                  onChange={(e) => setTrust2fa(e.target.checked)}
                  className="mt-0.5 accent-emerald-500"
                />
                <div className="text-xs leading-snug">
                  <span className="text-[var(--k-text)] font-medium flex items-center gap-1.5">
                    <ShieldCheck className="w-3.5 h-3.5 text-emerald-500" />
                    Trust this computer for 2FA (90 days)
                  </span>
                  <span className="text-[var(--k-text-muted)] block mt-0.5 text-[11px]">
                    Skip 6-digit 2FA codes on this device (revocable anytime in Settings).
                  </span>
                </div>
              </label>
            )}
          </div>

          <button
            type="submit"
            disabled={loading}
            className="w-full py-2.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-sm transition flex items-center justify-center gap-2 disabled:opacity-50"
          >
            <Lock className="w-3.5 h-3.5" />
            {loading
              ? 'Authenticating...'
              : initialized
                ? 'Sign In'
                : 'Initialize Vault'}
          </button>
        </form>
      </div>
    </div>
  );
};
