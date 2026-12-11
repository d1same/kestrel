import React, { useEffect, useState } from 'react';
import QRCode from 'qrcode';
import { ShieldCheck, Lock, QrCode, KeyRound, Eye, EyeOff, Laptop } from 'lucide-react';
import { api, ApiError, setAuthToken } from '../lib/api';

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
  const [mode, setMode] = useState<'password' | 'qr'>('password');
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [totpCode, setTotpCode] = useState('');
  const [totpRequired, setTotpRequired] = useState(false);
  const [showPass, setShowPass] = useState(false);
  const [ephemeral, setEphemeral] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [qrChallengeId, setQrChallengeId] = useState<string | null>(null);
  const [qrSecret, setQrSecret] = useState<string | null>(null);
  const [qrStatus, setQrStatus] = useState<string>('Generating ephemeral QR challenge...');

  useEffect(() => {
    if (mode !== 'qr' || !initialized) return;
    let cancelled = false;
    let pollTimer: number | null = null;

    const initQr = async () => {
      try {
        setError(null);
        setQrStatus('Generating ephemeral QR challenge...');
        const ch = await api.createQrChallenge();
        if (cancelled) return;
        setQrChallengeId(ch.challenge_id);
        setQrSecret(ch.poll_secret);
        const url = await QRCode.toDataURL(ch.qr_payload, {
          width: 210,
          margin: 2,
          color: { dark: '#09090B', light: '#FAFAFA' },
        });
        if (cancelled) return;
        setQrDataUrl(url);
        setQrStatus('Scan on your trusted phone or approve in Settings → Public-PC QR.');

        pollTimer = window.setInterval(async () => {
          try {
            const res = await api.pollQrChallenge(ch.challenge_id, ch.poll_secret);
            if (res.status === 'approved' && res.token && res.username) {
              if (pollTimer) clearInterval(pollTimer);
              setAuthToken(res.token, true);
              onAuthenticated(res.username, true, null, publicUrl);
            }
          } catch {
            if (pollTimer) clearInterval(pollTimer);
            setQrStatus('QR challenge expired. Refresh to generate a new code.');
          }
        }, 1800);
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : 'QR setup failed');
      }
    };

    initQr();
    return () => {
      cancelled = true;
      if (pollTimer) clearInterval(pollTimer);
    };
  }, [mode, initialized, onAuthenticated, publicUrl]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    try {
      const res = initialized
        ? await api.login(username, password, ephemeral, totpRequired ? totpCode : undefined)
        : await api.setupAdmin(username, password, ephemeral);
      setAuthToken(res.token, res.ephemeral);
      onAuthenticated(res.username, res.ephemeral, res.enroll_token, res.public_url ?? publicUrl);
    } catch (err) {
      if (err instanceof ApiError && err.totpRequired) {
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
        <div className="flex items-center justify-between mb-6 pb-4 border-b border-[var(--k-border)]">
          <div className="flex items-center gap-2.5">
            <img src="/icon-192.png" alt="Kestrel" className="w-8 h-8 rounded-lg" />
            <div>
              <h1 className="text-base font-semibold tracking-tight leading-tight">Kestrel</h1>
              <p className="text-[11px] text-[var(--k-text-muted)]">Private E2EE Remote Access</p>
            </div>
          </div>
          <span className="inline-flex items-center gap-1 text-[11px] font-medium px-2 py-0.5 rounded-md bg-emerald-500/10 text-emerald-500 border border-emerald-500/20">
            <ShieldCheck className="w-3 h-3" />
            Zero-Knowledge
          </span>
        </div>

        {initialized && (
          <div className="grid grid-cols-2 gap-1 p-1 bg-[var(--k-bg)] border border-[var(--k-border)] rounded-lg mb-5">
            <button
              type="button"
              onClick={() => setMode('password')}
              className={`flex items-center justify-center gap-1.5 py-1.5 text-xs font-medium rounded-md transition ${
                mode === 'password'
                  ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] shadow-xs'
                  : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
              }`}
            >
              <KeyRound className="w-3.5 h-3.5" />
              Credentials
            </button>
            <button
              type="button"
              onClick={() => setMode('qr')}
              className={`flex items-center justify-center gap-1.5 py-1.5 text-xs font-medium rounded-md transition ${
                mode === 'qr'
                  ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] shadow-xs'
                  : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
              }`}
            >
              <QrCode className="w-3.5 h-3.5" />
              Public PC QR
            </button>
          </div>
        )}

        {!initialized && (
          <div className="mb-5 p-3 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs text-[var(--k-text-muted)]">
            <strong className="block text-[var(--k-text)] mb-0.5">First-Time Vault Setup</strong>
            Create your administrator account (Argon2id hashed). Session encryption keys are negotiated peer-to-peer and never stored on the relay.
          </div>
        )}

        {error && (
          <div className="mb-4 p-2.5 rounded-lg bg-red-500/10 border border-red-500/25 text-xs text-red-400">
            {error}
          </div>
        )}

        {mode === 'password' || !initialized ? (
          <form onSubmit={handleSubmit} className="space-y-3.5">
            <div>
              <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                Username
              </label>
              <input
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
              <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                Password
              </label>
              <div className="relative">
                <input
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
                <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                  Authenticator 2FA Code
                </label>
                <input
                  type="text"
                  inputMode="numeric"
                  value={totpCode}
                  onChange={(e) => setTotpCode(e.target.value)}
                  placeholder="6-digit code"
                  autoFocus
                  maxLength={6}
                  className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-emerald-500/40 font-mono text-sm tracking-widest text-center text-[var(--k-text)] focus:outline-none focus:border-emerald-500"
                />
              </div>
            )}

            <label className="flex items-start gap-2.5 p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] cursor-pointer">
              <input
                type="checkbox"
                checked={ephemeral}
                onChange={(e) => setEphemeral(e.target.checked)}
                className="mt-0.5 accent-emerald-500"
              />
              <div className="text-xs leading-snug">
                <span className="text-[var(--k-text)] font-medium flex items-center gap-1.5">
                  <Laptop className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                  Public Computer Mode (RAM-Only)
                </span>
                <span className="text-[var(--k-text-muted)] block mt-0.5 text-[11px]">
                  Zero localStorage or disk writes; session clears on tab close.
                </span>
              </div>
            </label>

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
        ) : (
          <div className="flex flex-col items-center text-center space-y-3.5">
            <div className="p-2.5 bg-white rounded-xl border border-[var(--k-border)]">
              {qrDataUrl ? (
                <img src={qrDataUrl} alt="Public PC Login QR" className="w-48 h-48 rounded" />
              ) : (
                <div className="w-48 h-48 flex items-center justify-center text-xs text-zinc-500">
                  Loading QR...
                </div>
              )}
            </div>
            {qrChallengeId && (
              <div className="w-full px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs text-[var(--k-text)] select-all">
                {qrChallengeId}
              </div>
            )}
            <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">{qrStatus}</p>
            <div className="text-[11px] text-emerald-500 bg-emerald-500/10 border border-emerald-500/20 rounded-lg px-3 py-1.5 w-full">
              Passwordless public-PC approval • RAM-only ephemeral token
            </div>
            {qrSecret && (
              <button
                type="button"
                onClick={() => {
                  setMode('password');
                  setTimeout(() => setMode('qr'), 20);
                }}
                className="text-xs text-[var(--k-text-muted)] hover:text-[var(--k-text)] underline underline-offset-2"
              >
                Refresh QR Challenge
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
};
