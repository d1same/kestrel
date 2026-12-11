import React, { useEffect, useState } from 'react';
import QRCode from 'qrcode';
import { ShieldCheck, Lock, QrCode, KeyRound, Eye, EyeOff, Laptop } from 'lucide-react';
import { api, setAuthToken } from '../lib/api';

interface AuthGateProps {
  initialized: boolean;
  pangolinDetected: boolean;
  onAuthenticated: (username: string, ephemeral: boolean, enrollToken?: string | null) => void;
}

export const AuthGate: React.FC<AuthGateProps> = ({
  initialized,
  pangolinDetected,
  onAuthenticated,
}) => {
  const [mode, setMode] = useState<'password' | 'qr'>('password');
  const [username, setUsername] = useState('admin');
  const [password, setPassword] = useState('');
  const [showPass, setShowPass] = useState(false);
  const [ephemeral, setEphemeral] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // QR Login state (Public Computer safe mode)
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
          width: 220,
          margin: 2,
          color: { dark: '#22D3EE', light: '#0B0E14' },
        });
        if (cancelled) return;
        setQrDataUrl(url);
        setQrStatus('Scan from your trusted Android phone or approve in Settings → Public-PC QR.');

        pollTimer = window.setInterval(async () => {
          try {
            const res = await api.pollQrChallenge(ch.challenge_id, ch.poll_secret);
            if (res.status === 'approved' && res.token && res.username) {
              if (pollTimer) clearInterval(pollTimer);
              setAuthToken(res.token, true);
              onAuthenticated(res.username, true, null);
            }
          } catch {
            if (pollTimer) clearInterval(pollTimer);
            setQrStatus('QR code expired — click Refresh to generate a new challenge.');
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
  }, [mode, initialized, onAuthenticated]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    try {
      const res = initialized
        ? await api.login(username, password, ephemeral)
        : await api.setupAdmin(username, password, ephemeral);
      setAuthToken(res.token, res.ephemeral);
      onAuthenticated(res.username, res.ephemeral, res.enroll_token);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Authentication failed');
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="min-h-screen bg-[#0B0E14] flex items-center justify-center p-4 relative overflow-hidden">
      <div className="pointer-events-none absolute -top-40 -left-40 w-96 h-96 bg-cyan-500/10 rounded-full blur-3xl" />
      <div className="pointer-events-none absolute -bottom-40 -right-40 w-96 h-96 bg-emerald-500/10 rounded-full blur-3xl" />

      <div className="w-full max-w-md bg-[#131822] border border-[#1F2937] rounded-2xl p-7 shadow-2xl relative z-10">
        <div className="flex items-center justify-between mb-6">
          <div className="flex items-center gap-3">
            <img src="/kestrel.svg" alt="Kestrel" className="w-10 h-10" />
            <div>
              <h1 className="text-xl font-semibold text-white tracking-tight">Kestrel</h1>
              <p className="text-xs text-slate-400">Zero-Port E2EE Remote Access</p>
            </div>
          </div>
          <span className="inline-flex items-center gap-1.5 text-[11px] font-medium px-2.5 py-1 rounded-full bg-emerald-500/10 text-emerald-400 border border-emerald-500/25">
            <ShieldCheck className="w-3.5 h-3.5" />
            {pangolinDetected ? 'Pangolin TLS' : 'E2EE Ready'}
          </span>
        </div>

        {initialized && (
          <div className="grid grid-cols-2 gap-1.5 p-1 bg-[#0B0E14] border border-[#1F2937] rounded-xl mb-6">
            <button
              type="button"
              onClick={() => setMode('password')}
              className={`flex items-center justify-center gap-2 py-2 text-xs font-medium rounded-lg transition ${
                mode === 'password'
                  ? 'bg-cyan-500/15 text-cyan-300 border border-cyan-500/30'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              <KeyRound className="w-3.5 h-3.5" />
              Admin Sign In
            </button>
            <button
              type="button"
              onClick={() => setMode('qr')}
              className={`flex items-center justify-center gap-2 py-2 text-xs font-medium rounded-lg transition ${
                mode === 'qr'
                  ? 'bg-cyan-500/15 text-cyan-300 border border-cyan-500/30'
                  : 'text-slate-400 hover:text-slate-200'
              }`}
            >
              <QrCode className="w-3.5 h-3.5" />
              Public PC QR
            </button>
          </div>
        )}

        {!initialized && (
          <div className="mb-5 p-3.5 rounded-xl bg-cyan-500/10 border border-cyan-500/25 text-xs text-cyan-200">
            <strong className="block text-cyan-300 mb-0.5">First-Time Vault Setup</strong>
            Create your local admin credentials (Argon2id hashed). Your relay server never holds session decryption keys.
          </div>
        )}

        {error && (
          <div className="mb-4 p-3 rounded-xl bg-red-500/10 border border-red-500/30 text-xs text-red-300">
            {error}
          </div>
        )}

        {mode === 'password' || !initialized ? (
          <form onSubmit={handleSubmit} className="space-y-4">
            <div>
              <label className="block text-xs font-medium text-slate-300 mb-1.5">Username</label>
              <input
                type="text"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                required
                autoComplete="username"
                className="w-full px-3.5 py-2.5 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-sm text-white focus:outline-none focus:border-cyan-400/70"
              />
            </div>

            <div>
              <label className="block text-xs font-medium text-slate-300 mb-1.5">Password</label>
              <div className="relative">
                <input
                  type={showPass ? 'text' : 'password'}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  required
                  minLength={8}
                  placeholder="Minimum 8 characters"
                  autoComplete={initialized ? 'current-password' : 'new-password'}
                  className="w-full px-3.5 py-2.5 pr-10 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-sm text-white focus:outline-none focus:border-cyan-400/70"
                />
                <button
                  type="button"
                  onClick={() => setShowPass((v) => !v)}
                  className="absolute right-3 top-1/2 -translate-y-1/2 text-slate-400 hover:text-slate-200"
                  aria-label="Toggle password visibility"
                >
                  {showPass ? <EyeOff className="w-4 h-4" /> : <Eye className="w-4 h-4" />}
                </button>
              </div>
            </div>

            <label className="flex items-start gap-2.5 p-3 rounded-xl bg-[#0B0E14] border border-[#1F2937] cursor-pointer">
              <input
                type="checkbox"
                checked={ephemeral}
                onChange={(e) => setEphemeral(e.target.checked)}
                className="mt-0.5 accent-cyan-400"
              />
              <div className="text-xs">
                <span className="text-slate-200 font-medium flex items-center gap-1.5">
                  <Laptop className="w-3.5 h-3.5 text-cyan-400" />
                  Public Computer Mode (RAM-Only)
                </span>
                <span className="text-slate-400 block mt-0.5">
                  Never writes tokens to disk/localStorage; wipes automatically when tab closes.
                </span>
              </div>
            </label>

            <button
              type="submit"
              disabled={loading}
              className="w-full py-2.5 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] font-semibold text-sm transition flex items-center justify-center gap-2 disabled:opacity-50"
            >
              <Lock className="w-4 h-4" />
              {loading
                ? 'Authenticating...'
                : initialized
                  ? 'Unlock Fleet Console'
                  : 'Initialize Kestrel Vault'}
            </button>
          </form>
        ) : (
          <div className="flex flex-col items-center text-center space-y-4">
            <div className="p-3 bg-[#0B0E14] border border-cyan-500/30 rounded-2xl">
              {qrDataUrl ? (
                <img src={qrDataUrl} alt="Public PC Login QR" className="w-52 h-52 rounded-lg" />
              ) : (
                <div className="w-52 h-52 flex items-center justify-center text-xs text-slate-400">
                  Loading QR...
                </div>
              )}
            </div>
            {qrChallengeId && (
              <div className="w-full px-3 py-2 rounded-lg bg-[#0B0E14] border border-[#1F2937] font-mono text-xs text-cyan-300 select-all">
                {qrChallengeId}
              </div>
            )}
            <p className="text-xs text-slate-400 leading-relaxed">{qrStatus}</p>
            <div className="text-[11px] text-emerald-400/90 bg-emerald-500/10 border border-emerald-500/20 rounded-lg px-3 py-2 w-full">
              Zero passwords typed on this public computer • Ephemeral RAM-only session
            </div>
            {qrSecret && (
              <button
                type="button"
                onClick={() => {
                  setMode('password');
                  setTimeout(() => setMode('qr'), 20);
                }}
                className="text-xs text-cyan-400 hover:text-cyan-300"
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
