import React, { useEffect, useRef, useState } from 'react';
import QRCode from 'qrcode';
import {
  QrCode,
  ShieldCheck,
  KeyRound,
  Lock,
  MonitorSmartphone,
  RefreshCw,
  Copy,
  Check,
  Trash2,
  Globe,
  Camera,
  X,
} from 'lucide-react';
import { api } from '../lib/api';
import { buildAgentWsUrl, copyText } from '../lib/clipboard';
import { AuthSessionView } from '../lib/types';

interface SettingsPanelProps {
  enrollToken: string | null;
  publicUrl?: string | null;
  totpEnabled: boolean;
  onTotpChange: (enabled: boolean) => void;
  onEnrollTokenRotated: (next: string) => void;
  onToast: (msg: string) => void;
}

export const SettingsPanel: React.FC<SettingsPanelProps> = ({
  enrollToken,
  publicUrl,
  totpEnabled,
  onTotpChange,
  onEnrollTokenRotated,
  onToast,
}) => {
  // QR Public-PC Approver
  const [qrApproveInput, setQrApproveInput] = useState('');
  const [qrApproveResult, setQrApproveResult] = useState<{ ok: boolean; text: string } | null>(null);
  const [scannerOpen, setScannerOpen] = useState(false);

  // Change Password
  const [currentPw, setCurrentPw] = useState('');
  const [newPw, setNewPw] = useState('');
  const [pwMsg, setPwMsg] = useState<{ ok: boolean; text: string } | null>(null);

  // TOTP 2FA
  const [totpSetup, setTotpSetup] = useState<{ secret: string; qrUrl: string } | null>(null);
  const [totpVerifyCode, setTotpVerifyCode] = useState('');
  const [totpEnablePw, setTotpEnablePw] = useState('');
  const [totpDisablePw, setTotpDisablePw] = useState('');
  const [totpMsg, setTotpMsg] = useState<string | null>(null);

  // Active Login Sessions
  const [sessions, setSessions] = useState<AuthSessionView[]>([]);
  const [copiedEnroll, setCopiedEnroll] = useState(false);

  const wsUrl = buildAgentWsUrl(publicUrl);
  const agentEnrollCmd = `kestrel-agent --server "${wsUrl}" --token "${enrollToken || '<ENROLL_TOKEN>'}"`;

  const loadSessions = () => {
    api
      .listSessions()
      .then(setSessions)
      .catch(() => {});
  };

  useEffect(() => {
    loadSessions();
  }, []);

  const handleApproveQr = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!qrApproveInput.trim()) return;
    try {
      await api.approveQrChallenge(qrApproveInput.trim());
      setQrApproveResult({
        ok: true,
        text: 'Approved. Public browser now has a RAM-only ephemeral session.',
      });
      setQrApproveInput('');
      loadSessions();
    } catch (err) {
      setQrApproveResult({
        ok: false,
        text: err instanceof Error ? err.message : 'Approval failed',
      });
    }
  };

  const handleStartCameraScan = async () => {
    if (!('BarcodeDetector' in window) || !navigator.mediaDevices?.getUserMedia) {
      onToast('Camera QR scanner requires Chrome/Edge over HTTPS (e.g. your Pangolin/Tailscale URL). Paste the qr_ code below instead.');
      return;
    }
    setScannerOpen(true);
  };

  const handleChangePassword = async (e: React.FormEvent) => {
    e.preventDefault();
    setPwMsg(null);
    try {
      await api.changePassword(currentPw, newPw);
      setCurrentPw('');
      setNewPw('');
      setPwMsg({ ok: true, text: 'Password updated cleanly (Argon2id).' });
      onToast('Vault password updated');
    } catch (err) {
      setPwMsg({
        ok: false,
        text: err instanceof Error ? err.message : 'Failed to change password',
      });
    }
  };

  const handleBeginTotp = async () => {
    setTotpMsg(null);
    try {
      const res = await api.totpSetup();
      const qrUrl = await QRCode.toDataURL(res.otpauth_uri, {
        width: 180,
        margin: 2,
        color: { dark: '#09090B', light: '#FAFAFA' },
      });
      setTotpSetup({ secret: res.secret, qrUrl });
    } catch (err) {
      setTotpMsg(err instanceof Error ? err.message : 'Failed to start 2FA setup');
    }
  };

  const handleConfirmTotp = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!totpSetup) return;
    setTotpMsg(null);
    try {
      await api.totpEnable(totpSetup.secret, totpVerifyCode, totpEnablePw);
      setTotpSetup(null);
      setTotpVerifyCode('');
      setTotpEnablePw('');
      onTotpChange(true);
      onToast('TOTP 2FA enabled');
    } catch (err) {
      setTotpMsg(err instanceof Error ? err.message : 'Invalid password or 6-digit code');
    }
  };

  const handleDisableTotp = async (e: React.FormEvent) => {
    e.preventDefault();
    setTotpMsg(null);
    try {
      await api.totpDisable(totpDisablePw);
      setTotpDisablePw('');
      onTotpChange(false);
      onToast('TOTP 2FA disabled');
    } catch (err) {
      setTotpMsg(err instanceof Error ? err.message : 'Failed to disable 2FA');
    }
  };

  const handleRotateEnroll = async () => {
    if (!window.confirm('Rotate enrollment token? Existing enrolled devices stay connected; new enrollments must use the new token.')) {
      return;
    }
    try {
      const res = await api.rotateEnrollToken();
      onEnrollTokenRotated(res.enroll_token);
      onToast('New enrollment token generated');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Token rotation failed');
    }
  };

  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-base font-semibold">Settings & Security</h1>
        <p className="text-xs text-[var(--k-text-muted)]">
          Manage vault security, TOTP 2FA, active login sessions, enrollment tokens, and tunnel/VPN connectivity.
        </p>
      </div>

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4 max-w-5xl">
        {/* Server Address */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center gap-2">
            <Globe className="w-4 h-4 text-[var(--k-text-muted)]" />
            <h2 className="text-sm font-semibold">Server Address</h2>
          </div>
          <div className="space-y-2 text-xs">
            <div className="flex items-center justify-between p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)]">
              <span className="text-[var(--k-text-muted)]">Public URL</span>
              <span className="font-mono text-[11px]">{publicUrl || 'Current host'}</span>
            </div>
            <div className="flex items-center justify-between p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)]">
              <span className="text-[var(--k-text-muted)]">Agent Endpoint</span>
              <span className="font-mono text-[11px] truncate max-w-[230px]" title={wsUrl}>
                {wsUrl}
              </span>
            </div>
          </div>
          <p className="text-[11px] text-[var(--k-text-muted)]">
            Works over Pangolin, Tailscale/WireGuard VPN, or LAN with zero open router ports.
          </p>
        </div>

        {/* Enroll Permanent Device + Token Rotation */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <KeyRound className="w-4 h-4 text-[var(--k-text-muted)]" />
              <h2 className="text-sm font-semibold">Device Enrollment Token</h2>
            </div>
            <button
              onClick={handleRotateEnroll}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium"
            >
              <RefreshCw className="w-3 h-3" />
              Rotate Token
            </button>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Run on Windows, macOS, or Linux to enroll an unattended machine outbound over WSS/HTTPS:
          </p>
          <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] break-all">
            {agentEnrollCmd}
          </div>
          <button
            onClick={async () => {
              const ok = await copyText(agentEnrollCmd);
              if (ok) {
                setCopiedEnroll(true);
                onToast('Enrollment command copied');
                setTimeout(() => setCopiedEnroll(false), 2000);
              }
            }}
            className="px-3 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs inline-flex items-center gap-1.5"
          >
            {copiedEnroll ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
            {copiedEnroll ? 'Copied' : 'Copy Command'}
          </button>
        </div>

        {/* Public-PC QR Login Approver */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <QrCode className="w-4 h-4 text-[var(--k-text-muted)]" />
              <h2 className="text-sm font-semibold">Approve Public-PC QR Login</h2>
            </div>
            <button
              type="button"
              onClick={handleStartCameraScan}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium"
            >
              <Camera className="w-3 h-3" />
              Scan QR
            </button>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Approve a RAM-only login on an untrusted computer without typing your password there.
          </p>
          <form onSubmit={handleApproveQr} className="flex gap-2">
            <input
              value={qrApproveInput}
              onChange={(e) => setQrApproveInput(e.target.value)}
              placeholder="qr_... or kestrel-qr:qr_..."
              className="flex-1 px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs focus:outline-none focus:border-[var(--k-text-muted)]"
            />
            <button
              type="submit"
              className="px-3.5 py-2 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-medium text-xs shrink-0"
            >
              Approve
            </button>
          </form>
          {qrApproveResult && (
            <div
              className={`p-2.5 rounded-lg border text-xs ${
                qrApproveResult.ok
                  ? 'bg-emerald-500/10 border-emerald-500/25 text-emerald-500'
                  : 'bg-red-500/10 border-red-500/25 text-red-400'
              }`}
            >
              {qrApproveResult.text}
            </div>
          )}
        </div>

        {/* TOTP 2FA */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <ShieldCheck className="w-4 h-4 text-emerald-500" />
              <h2 className="text-sm font-semibold">Two-Factor Authentication (TOTP)</h2>
            </div>
            <span
              className={`text-[11px] font-medium px-2 py-0.5 rounded-md border ${
                totpEnabled
                  ? 'bg-emerald-500/10 text-emerald-500 border-emerald-500/20'
                  : 'bg-[var(--k-surface-2)] text-[var(--k-text-muted)] border-[var(--k-border)]'
              }`}
            >
              {totpEnabled ? 'Enabled' : 'Off'}
            </span>
          </div>
          {totpMsg && (
            <div className="p-2 rounded-lg bg-red-500/10 border border-red-500/20 text-xs text-red-400">
              {totpMsg}
            </div>
          )}
          {!totpEnabled ? (
            !totpSetup ? (
              <div className="space-y-2.5">
                <p className="text-xs text-[var(--k-text-muted)]">
                  Protect vault sign-ins with any RFC 6238 authenticator app (1Password, Bitwarden, Google Authenticator, Aegis).
                </p>
                <button
                  onClick={handleBeginTotp}
                  className="px-3.5 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs"
                >
                  Enable TOTP 2FA
                </button>
              </div>
            ) : (
              <form onSubmit={handleConfirmTotp} className="space-y-3">
                <div className="flex items-center gap-4">
                  <img
                    src={totpSetup.qrUrl}
                    alt="TOTP QR"
                    className="w-28 h-28 rounded-lg bg-white p-1.5 border border-[var(--k-border)]"
                  />
                  <div className="space-y-1.5 text-xs flex-1 min-w-0">
                    <div className="text-[var(--k-text-muted)]">Scan QR or enter secret manually:</div>
                    <div className="p-2 rounded bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] break-all select-all">
                      {totpSetup.secret}
                    </div>
                  </div>
                </div>
                <div className="flex flex-wrap gap-2">
                  <input
                    type="password"
                    value={totpEnablePw}
                    onChange={(e) => setTotpEnablePw(e.target.value)}
                    placeholder="Confirm vault password"
                    required
                    className="flex-1 min-w-[160px] px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  />
                  <input
                    value={totpVerifyCode}
                    onChange={(e) => setTotpVerifyCode(e.target.value)}
                    placeholder="6-digit code"
                    maxLength={6}
                    required
                    className="w-32 px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs"
                  />
                  <button
                    type="submit"
                    className="px-3.5 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white font-medium text-xs"
                  >
                    Verify & Enable
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setTotpSetup(null);
                      setTotpEnablePw('');
                    }}
                    className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] text-xs"
                  >
                    Cancel
                  </button>
                </div>
              </form>
            )
          ) : (
            <form onSubmit={handleDisableTotp} className="flex gap-2">
              <input
                type="password"
                value={totpDisablePw}
                onChange={(e) => setTotpDisablePw(e.target.value)}
                placeholder="Confirm vault password to disable"
                required
                className="flex-1 px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
              />
              <button
                type="submit"
                className="px-3 py-1.5 rounded-lg bg-red-500/15 hover:bg-red-500/25 border border-red-500/30 text-red-400 font-medium text-xs shrink-0"
              >
                Disable 2FA
              </button>
            </form>
          )}
        </div>

        {/* Change Password */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center gap-2">
            <Lock className="w-4 h-4 text-[var(--k-text-muted)]" />
            <h2 className="text-sm font-semibold">Change Password</h2>
          </div>
          <form onSubmit={handleChangePassword} className="space-y-2.5">
            <input
              type="password"
              value={currentPw}
              onChange={(e) => setCurrentPw(e.target.value)}
              placeholder="Current password"
              required
              className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
            />
            <input
              type="password"
              value={newPw}
              onChange={(e) => setNewPw(e.target.value)}
              placeholder="New password (min 8 chars)"
              minLength={8}
              required
              className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
            />
            <div className="flex items-center justify-between gap-2">
              <button
                type="submit"
                className="px-3.5 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs"
              >
                Update Password
              </button>
              {pwMsg && (
                <span className={`text-xs ${pwMsg.ok ? 'text-emerald-500' : 'text-red-400'}`}>
                  {pwMsg.text}
                </span>
              )}
            </div>
          </form>
        </div>

        {/* Active Login Sessions Manager */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <MonitorSmartphone className="w-4 h-4 text-[var(--k-text-muted)]" />
              <h2 className="text-sm font-semibold">Active Sessions ({sessions.length})</h2>
            </div>
            <button
              onClick={async () => {
                try {
                  const res = await api.revokeAllOtherSessions();
                  loadSessions();
                  onToast(`Revoked ${res.revoked_count} other session(s)`);
                } catch (err) {
                  onToast(err instanceof Error ? err.message : 'Failed to revoke sessions');
                }
              }}
              className="text-[11px] text-red-400 hover:text-red-300 font-medium"
            >
              Revoke All Others
            </button>
          </div>
          <div className="space-y-1.5 max-h-48 overflow-y-auto">
            {sessions.map((s) => (
              <div
                key={s.session_id}
                className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex items-center justify-between gap-2 text-xs"
              >
                <div className="min-w-0">
                  <div className="flex items-center gap-1.5">
                    <span className="font-mono text-[11px]">{s.ip}</span>
                    {s.is_current && (
                      <span className="text-[10px] px-1.5 py-0.5 rounded bg-emerald-500/10 text-emerald-500">
                        This device
                      </span>
                    )}
                    {s.ephemeral && (
                      <span className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/10 text-amber-500">
                        RAM-Only
                      </span>
                    )}
                  </div>
                  <div className="text-[10px] text-[var(--k-text-muted)] truncate mt-0.5">
                    {s.user_agent}
                  </div>
                </div>
                {!s.is_current && (
                  <button
                    onClick={async () => {
                      try {
                        await api.revokeSession(s.session_id);
                        loadSessions();
                        onToast('Session revoked');
                      } catch (err) {
                        onToast(err instanceof Error ? err.message : 'Failed to revoke session');
                      }
                    }}
                    aria-label="Revoke session"
                    className="p-1 rounded text-[var(--k-text-muted)] hover:text-red-400 shrink-0"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                )}
              </div>
            ))}
          </div>
        </div>
      </div>

      {scannerOpen && (
        <QrCameraScannerModal
          onDetected={async (val) => {
            setScannerOpen(false);
            setQrApproveInput(val);
            try {
              await api.approveQrChallenge(val);
              setQrApproveResult({ ok: true, text: 'QR scanned & approved cleanly.' });
              loadSessions();
            } catch (err) {
              setQrApproveResult({
                ok: false,
                text: err instanceof Error ? err.message : 'Approval failed',
              });
            }
          }}
          onClose={() => setScannerOpen(false)}
        />
      )}
    </div>
  );
};

const QrCameraScannerModal: React.FC<{
  onDetected: (val: string) => void;
  onClose: () => void;
}> = ({ onDetected, onClose }) => {
  const [videoEl, setVideoEl] = useState<HTMLVideoElement | null>(null);
  const [camErr, setCamErr] = useState<string | null>(null);
  const onDetectedRef = useRef(onDetected);
  onDetectedRef.current = onDetected;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onCloseRef.current();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  useEffect(() => {
    if (!videoEl) return;
    let stream: MediaStream | null = null;
    let timer: number | null = null;
    let active = true;
    let busy = false;

    navigator.mediaDevices
      .getUserMedia({ video: { facingMode: 'environment' } })
      .then((s) => {
        if (!active) {
          s.getTracks().forEach((t) => t.stop());
          return;
        }
        stream = s;
        videoEl.srcObject = s;
        videoEl.play().catch(() => {});

        const DetectorCtor = (window as unknown as {
          BarcodeDetector?: new (opts: { formats: string[] }) => {
            detect: (img: HTMLVideoElement) => Promise<Array<{ rawValue: string }>>;
          };
        }).BarcodeDetector;
        if (DetectorCtor) {
          const detector = new DetectorCtor({ formats: ['qr_code'] });
          timer = window.setInterval(async () => {
            if (!active || busy) return;
            busy = true;
            try {
              const codes = await detector.detect(videoEl);
              if (active && codes.length > 0 && codes[0].rawValue) {
                active = false;
                if (timer) {
                  clearInterval(timer);
                  timer = null;
                }
                stream?.getTracks().forEach((t) => t.stop());
                onDetectedRef.current(codes[0].rawValue);
              }
            } catch {
              // ignore transient frame decode errors
            } finally {
              busy = false;
            }
          }, 400);
        }
      })
      .catch((e) => setCamErr(e instanceof Error ? e.message : 'Camera permission denied'));

    return () => {
      active = false;
      if (timer) clearInterval(timer);
      stream?.getTracks().forEach((t) => t.stop());
    };
  }, [videoEl]);

  return (
    <div
      className="fixed inset-0 z-50 bg-black/75 flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        className="w-full max-w-sm bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-4 space-y-3"
      >
        <div className="flex items-center justify-between">
          <span className="text-sm font-semibold">Scan Public-PC Login QR</span>
          <button onClick={onClose} aria-label="Close scanner" className="p-1">
            <X className="w-4 h-4" />
          </button>
        </div>
        {camErr ? (
          <div className="p-3 rounded-lg bg-red-500/10 text-xs text-red-400">{camErr}</div>
        ) : (
          <video ref={setVideoEl} playsInline muted className="w-full rounded-lg bg-black aspect-square object-cover" />
        )}
      </div>
    </div>
  );
};
