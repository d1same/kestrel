import React, { useState } from 'react';
import { Lock, Eye, EyeOff } from 'lucide-react';
import {
  api,
  ApiError,
  getTrusted2faToken,
  setAuthToken,
  setTrusted2faToken,
} from '../lib/api';

import { BrandingConfig } from '../lib/types';

interface AuthGateProps {
  initialized: boolean;
  publicUrl?: string | null;
  branding?: BrandingConfig;
  onAuthenticated: (
    username: string,
    ephemeral: boolean,
    enrollToken?: string | null,
    publicUrl?: string | null,
    role?: 'admin' | 'technician' | 'viewer'
  ) => void;
}

export const AuthGate: React.FC<AuthGateProps> = ({
  initialized,
  publicUrl,
  branding,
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
            totpRequired ? totpCode.replace(/\s+/g, '') : undefined,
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
      onAuthenticated(
        res.username,
        res.ephemeral,
        res.enroll_token,
        res.public_url ?? publicUrl,
        initialized ? res.role : 'admin'
      );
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
    <div
      className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex items-center justify-center p-4"
      style={{
        backgroundImage:
          'radial-gradient(700px circle at 50% -10%, var(--k-accent-soft), transparent 60%)',
      }}
    >
      <div className="w-full max-w-[380px] k-modal rounded-lg p-6">
        <div className="flex items-center gap-3 mb-6">
          <img
            src={branding?.logo_data_url || '/icon-192.png'}
            alt={branding?.brand_name || 'Kestrel'}
            className="w-8 h-8 rounded-md shrink-0 object-contain"
          />
          <div>
            <h1 className="text-[15px] font-semibold tracking-tight leading-tight">
              {branding?.brand_name || 'Kestrel'}
            </h1>
            <p className="text-xs text-[var(--k-text-muted)]">
              {initialized
                ? branding?.tagline || 'Sign in to your fleet console'
                : 'Create administrator account'}
            </p>
          </div>
        </div>

        {!initialized && (
          <div className="mb-4 px-3 py-2.5 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs text-[var(--k-text-muted)] leading-relaxed">
            Set up your initial username and password to secure this Kestrel server.
          </div>
        )}

        {error && (
          <div className="mb-4 px-3 py-2 rounded-md bg-red-500/10 border border-red-500/25 text-xs text-red-400">
            {error}
          </div>
        )}

        <form onSubmit={handleSubmit} className="space-y-4">
          <div>
            <label
              htmlFor="kestrel-username"
              className="block text-xs font-medium text-[var(--k-text-muted)] mb-1.5"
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
              placeholder="admin"
              autoComplete="username"
              className="w-full px-3 py-2 rounded-md k-input text-sm"
            />
          </div>

          <div>
            <label
              htmlFor="kestrel-password"
              className="block text-xs font-medium text-[var(--k-text-muted)] mb-1.5"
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
                className="w-full px-3 py-2 pr-9 rounded-md k-input text-sm"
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
                className="block text-xs font-medium text-[var(--k-text-muted)] mb-1.5"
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
                onChange={(e) => setTotpCode(e.target.value.replace(/[^\d\s]/g, ''))}
                placeholder="000 000"
                autoFocus
                maxLength={10}
                className="w-full px-3 py-2 rounded-md k-input font-mono text-sm tracking-widest text-center"
              />
            </div>
          )}

          <div className="space-y-2.5 pt-1 border-t border-[var(--k-border-subtle)]">
            <label className="flex items-start gap-2.5 cursor-pointer pt-2">
              <input
                type="checkbox"
                checked={rememberComputer}
                onChange={(e) => {
                  const next = e.target.checked;
                  setRememberComputer(next);
                  if (!next) setTrust2fa(false);
                }}
                className="mt-0.5 accent-[var(--k-accent)]"
              />
              <div className="text-xs leading-snug">
                <span className="text-[var(--k-text)] font-medium block">
                  Keep me signed in (90 days)
                </span>
                <span className="text-[var(--k-text-subtle)] block mt-0.5 text-[11px]">
                  Uncheck on shared computers.
                </span>
              </div>
            </label>

            {initialized && rememberComputer && (
              <label className="flex items-start gap-2.5 cursor-pointer">
                <input
                  type="checkbox"
                  checked={trust2fa}
                  onChange={(e) => setTrust2fa(e.target.checked)}
                  className="mt-0.5 accent-[var(--k-accent)]"
                />
                <div className="text-xs leading-snug">
                  <span className="text-[var(--k-text)] font-medium block">
                    Trust this computer for 2FA
                  </span>
                  <span className="text-[var(--k-text-subtle)] block mt-0.5 text-[11px]">
                    Skip 6-digit codes here (revocable anytime in Settings).
                  </span>
                </div>
              </label>
            )}
          </div>

          <button
            type="submit"
            disabled={loading}
            className="w-full py-2.5 rounded-md k-btn-primary font-medium text-sm flex items-center justify-center gap-2 disabled:opacity-50"
          >
            <Lock className="w-3.5 h-3.5" />
            {loading
              ? 'Authenticating…'
              : initialized
                ? 'Sign In'
                : 'Create Admin Account'}
          </button>
        </form>
      </div>
    </div>
  );
};
