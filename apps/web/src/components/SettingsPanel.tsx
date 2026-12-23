import React, { useEffect, useState } from 'react';
import {
  ShieldCheck,
  KeyRound,
  Lock,
  Timer,
  MonitorSmartphone,
  RefreshCw,
  Copy,
  Check,
  Trash2,
  Globe,
  Bell,
  Send,
} from 'lucide-react';
import { api } from '../lib/api';
import { buildAgentWsUrl, copyText } from '../lib/clipboard';
import { AuthSessionView, BrandingConfig, UserRole, WebhookConfig } from '../lib/types';
import { TeamAndBrandingSection } from './settings/TeamAndBrandingSection';
import { SecurityPlatformSection } from './settings/SecurityPlatformSection';

export const IDLE_LOCK_OPTIONS: Array<{ value: number; label: string }> = [
  { value: 0, label: 'Never' },
  { value: 10, label: '10 minutes' },
  { value: 20, label: '20 minutes' },
  { value: 30, label: '30 minutes' },
  { value: 60, label: '1 hour' },
  { value: 120, label: '2 hours' },
  { value: 240, label: '4 hours' },
];

interface SettingsPanelProps {
  username?: string;
  role?: UserRole;
  enrollToken: string | null;
  publicUrl?: string | null;
  totpEnabled: boolean;
  idleLockMinutes: number;
  onIdleLockChange: (minutes: number) => void;
  onTotpChange: (enabled: boolean) => void;
  onEnrollTokenRotated: (next: string) => void;
  onBrandingUpdated?: (cfg: BrandingConfig) => void;
  onToast: (msg: string) => void;
}

export const SettingsPanel: React.FC<SettingsPanelProps> = ({
  username = 'admin',
  role = 'admin',
  enrollToken,
  publicUrl,
  totpEnabled,
  idleLockMinutes,
  onIdleLockChange,
  onTotpChange,
  onEnrollTokenRotated,
  onBrandingUpdated,
  onToast,
}) => {
  const [lastActiveLockMins, setLastActiveLockMins] = useState<number>(
    idleLockMinutes > 0 ? idleLockMinutes : 10
  );
  useEffect(() => {
    if (idleLockMinutes > 0) setLastActiveLockMins(idleLockMinutes);
  }, [idleLockMinutes]);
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

  // Webhook Alerts
  const [webhook, setWebhook] = useState<WebhookConfig>({
    enabled: false,
    url: '',
    events: {
      agent_online: false,
      agent_offline: true,
      session_started: true,
      login_failed: true,
      patch_completed: true,
    },
  });
  const [webhookSaving, setWebhookSaving] = useState(false);
  const [webhookTesting, setWebhookTesting] = useState(false);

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
    api
      .getWebhooks()
      .then(setWebhook)
      .catch(() => {});
  }, []);

  const handleSaveWebhook = async (e: React.FormEvent) => {
    e.preventDefault();
    setWebhookSaving(true);
    try {
      const saved = await api.putWebhooks(webhook);
      setWebhook(saved);
      onToast('Webhook alert settings saved');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to save webhook settings');
    } finally {
      setWebhookSaving(false);
    }
  };

  const handleTestWebhook = async () => {
    if (!webhook.url.trim()) {
      onToast('Enter a Discord, Slack, ntfy, or JSON webhook URL first');
      return;
    }
    setWebhookTesting(true);
    try {
      const res = await api.testWebhook(webhook.url);
      onToast(res.message || 'Test alert delivered');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Test webhook failed');
    } finally {
      setWebhookTesting(false);
    }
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
      const [res, QRCodeMod] = await Promise.all([api.totpSetup(), import('qrcode')]);
      const qrUrl = await QRCodeMod.default.toDataURL(res.otpauth_uri, {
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
    <div className="space-y-6 w-full">
      <div>
        <h1 className="text-[17px] font-semibold tracking-tight">Settings</h1>
        <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
          Server endpoints, authentication, active sessions, API tokens, and webhook alerts.
        </p>
      </div>

      <div className="grid grid-cols-1 2xl:grid-cols-2 gap-6 items-start">

      {/* Section 1: Server & Enrollment */}
      <section className="space-y-2">
        <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
          Server &amp; Enrollment
        </h2>
        <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] overflow-hidden">
          <div className="px-4 py-3 flex items-center justify-between gap-4 text-xs">
            <div className="flex items-center gap-2 text-[var(--k-text-muted)]">
              <Globe className="w-3.5 h-3.5 shrink-0" />
              <span>Public URL</span>
            </div>
            <span className="font-mono text-[11px] truncate">{publicUrl || 'Current host'}</span>
          </div>

          <div className="px-4 py-3 flex items-center justify-between gap-4 text-xs">
            <span className="text-[var(--k-text-muted)] pl-5">Agent Endpoint</span>
            <span className="font-mono text-[11px] truncate max-w-[340px]" title={wsUrl}>
              {wsUrl}
            </span>
          </div>

          <div className="p-4 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <KeyRound className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                <span className="text-[13px] font-medium">Device Enrollment Command</span>
              </div>
              <button
                onClick={handleRotateEnroll}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md k-btn-ghost text-[11px] font-medium"
              >
                <RefreshCw className="w-3 h-3" />
                Rotate Token
              </button>
            </div>
            <div className="px-3 py-2 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] break-all text-[var(--k-text-muted)]">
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
              className="px-3 py-1.5 rounded-md k-btn-secondary font-medium text-xs inline-flex items-center gap-1.5"
            >
              {copiedEnroll ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              {copiedEnroll ? 'Copied' : 'Copy Command'}
            </button>
          </div>
        </div>
      </section>

      {/* Section 2: Security (2FA + Password) */}
      <section className="space-y-2">
        <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
          Security
        </h2>
        <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] overflow-hidden">
          {/* TOTP 2FA */}
          <div className="p-4 space-y-3">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <ShieldCheck className="w-4 h-4 text-[var(--k-text-muted)]" />
                <div>
                  <div className="text-[13px] font-medium">Two-Factor Authentication (TOTP)</div>
                  <div className="text-xs text-[var(--k-text-muted)]">
                    RFC 6238 authenticator app protection for vault sign-ins.
                  </div>
                </div>
              </div>
              <span
                className={`text-[11px] font-medium ${
                  totpEnabled ? 'text-emerald-400' : 'text-[var(--k-text-subtle)]'
                }`}
              >
                {totpEnabled ? 'Enabled' : 'Off'}
              </span>
            </div>

            {totpMsg && (
              <div className="px-3 py-2 rounded-md bg-red-500/10 border border-red-500/20 text-xs text-red-400">
                {totpMsg}
              </div>
            )}

            {!totpEnabled ? (
              !totpSetup ? (
                <button
                  onClick={handleBeginTotp}
                  className="px-3 py-1.5 rounded-md k-btn-secondary font-medium text-xs"
                >
                  Enable 2FA
                </button>
              ) : (
                <form onSubmit={handleConfirmTotp} className="space-y-3 pt-1">
                  <div className="flex items-center gap-4">
                    <img
                      src={totpSetup.qrUrl}
                      alt="TOTP QR"
                      className="w-28 h-28 rounded-md bg-white p-1.5 border border-[var(--k-border)]"
                    />
                    <div className="space-y-1.5 text-xs flex-1 min-w-0">
                      <div className="text-[var(--k-text-muted)]">Scan QR or enter secret manually:</div>
                      <div className="p-2 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] break-all select-all">
                        {totpSetup.secret}
                      </div>
                    </div>
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <input
                      type="password"
                      value={totpEnablePw}
                      onChange={(e) => setTotpEnablePw(e.target.value)}
                      placeholder="Confirm password"
                      required
                      className="flex-1 min-w-[160px] px-3 py-1.5 rounded-md k-input text-xs"
                    />
                    <input
                      value={totpVerifyCode}
                      onChange={(e) => setTotpVerifyCode(e.target.value)}
                      placeholder="6-digit code"
                      maxLength={6}
                      required
                      className="w-32 px-3 py-1.5 rounded-md k-input font-mono text-xs"
                    />
                    <button
                      type="submit"
                      className="px-3.5 py-1.5 rounded-md k-btn-primary font-medium text-xs"
                    >
                      Verify &amp; Enable
                    </button>
                    <button
                      type="button"
                      onClick={() => {
                        setTotpSetup(null);
                        setTotpEnablePw('');
                      }}
                      className="px-2.5 py-1.5 rounded-md k-btn-ghost text-xs"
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
                  className="flex-1 px-3 py-1.5 rounded-md k-input text-xs"
                />
                <button
                  type="submit"
                  className="px-3 py-1.5 rounded-md bg-red-500/12 hover:bg-red-500/20 border border-red-500/30 text-red-400 font-medium text-xs shrink-0"
                >
                  Disable 2FA
                </button>
              </form>
            )}
          </div>

          {/* Lock Screen (Idle Auto-Lock) */}
          <div className="p-4 flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-2.5 min-w-0">
              <Timer className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
              <div>
                <div className="text-[13px] font-medium">Lock Screen (Idle Auto-Lock)</div>
                <div className="text-xs text-[var(--k-text-muted)]">
                  Automatically lock the console and require sign-in after inactivity.
                </div>
              </div>
            </div>
            {role === 'admin' ? (
              <div className="flex items-center gap-2.5 shrink-0">
                <button
                  type="button"
                  role="switch"
                  aria-checked={idleLockMinutes > 0}
                  aria-label="Enable idle lock screen"
                  onClick={() =>
                    onIdleLockChange(idleLockMinutes > 0 ? 0 : lastActiveLockMins || 10)
                  }
                  data-checked={idleLockMinutes > 0 ? 'true' : 'false'}
                  className="k-switch"
                >
                  <span className="k-switch-thumb" />
                </button>
                <select
                  aria-label="Lock screen timeout"
                  value={idleLockMinutes}
                  onChange={(e) => onIdleLockChange(Number(e.target.value))}
                  className="px-2.5 py-1.5 rounded-md k-input text-xs min-w-[122px]"
                >
                  {IDLE_LOCK_OPTIONS.map((opt) => (
                    <option key={opt.value} value={opt.value}>
                      {opt.label}
                    </option>
                  ))}
                  {!IDLE_LOCK_OPTIONS.some((opt) => opt.value === idleLockMinutes) && (
                    <option value={idleLockMinutes}>{idleLockMinutes} minutes</option>
                  )}
                </select>
              </div>
            ) : (
              <span className="text-xs text-[var(--k-text-muted)]">
                {idleLockMinutes <= 0
                  ? 'Never'
                  : IDLE_LOCK_OPTIONS.find((o) => o.value === idleLockMinutes)?.label ??
                    `${idleLockMinutes} minutes`}
              </span>
            )}
          </div>

          {/* Change Password */}
          <div className="p-4 space-y-3">
            <div className="flex items-center gap-2">
              <Lock className="w-4 h-4 text-[var(--k-text-muted)]" />
              <span className="text-[13px] font-medium">Change Password</span>
            </div>
            <form onSubmit={handleChangePassword} className="space-y-2.5">
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                <input
                  type="password"
                  value={currentPw}
                  onChange={(e) => setCurrentPw(e.target.value)}
                  placeholder="Current password"
                  required
                  className="px-3 py-2 rounded-md k-input text-xs"
                />
                <input
                  type="password"
                  value={newPw}
                  onChange={(e) => setNewPw(e.target.value)}
                  placeholder="New password (min 8 chars)"
                  minLength={8}
                  required
                  className="px-3 py-2 rounded-md k-input text-xs"
                />
              </div>
              <div className="flex items-center gap-3">
                <button
                  type="submit"
                  className="px-3.5 py-1.5 rounded-md k-btn-secondary font-medium text-xs"
                >
                  Update Password
                </button>
                {pwMsg && (
                  <span className={`text-xs ${pwMsg.ok ? 'text-emerald-400' : 'text-red-400'}`}>
                    {pwMsg.text}
                  </span>
                )}
              </div>
            </form>
          </div>
        </div>
      </section>

      {/* Section 3: Active Login Sessions */}
      <section className="space-y-2">
        <div className="flex items-center justify-between gap-2">
          <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
            Active Sessions ({sessions.length})
          </h2>
          <button
            onClick={async () => {
              try {
                const res = await api.revokeAllOtherSessions();
                loadSessions();
                const trusted = res.revoked_trusted_devices ?? 0;
                onToast(
                  trusted > 0
                    ? `Revoked ${res.revoked_count} other session(s) & ${trusted} trusted 2FA device(s)`
                    : `Revoked ${res.revoked_count} other session(s) & trusted 2FA devices`
                );
              } catch (err) {
                onToast(err instanceof Error ? err.message : 'Failed to revoke sessions');
              }
            }}
            className="text-[11px] text-red-400 hover:text-red-300 font-medium"
          >
            Revoke Others &amp; Trusted 2FA
          </button>
        </div>
        <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] max-h-60 overflow-y-auto">
          {sessions.map((s) => (
            <div
              key={s.session_id}
              className="px-4 py-2.5 flex items-center justify-between gap-3 text-xs"
            >
              <div className="flex items-center gap-3 min-w-0">
                <MonitorSmartphone className="w-4 h-4 text-[var(--k-text-subtle)] shrink-0" />
                <div className="min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="font-mono text-[11px]">{s.ip}</span>
                    {s.is_current && (
                      <span className="text-[10px] font-medium text-emerald-400">Current</span>
                    )}
                    {s.ephemeral && (
                      <span className="text-[10px] font-medium text-amber-400">RAM-Only</span>
                    )}
                  </div>
                  <div className="text-[11px] text-[var(--k-text-muted)] truncate mt-0.5">
                    {s.user_agent}
                  </div>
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
                  className="p-1.5 rounded-md text-[var(--k-text-subtle)] hover:text-red-400 hover:bg-red-500/10 shrink-0"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                </button>
              )}
            </div>
          ))}
        </div>
      </section>

      {/* Section 4: Webhook Alerts */}
      <section className="space-y-2">
        <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
          Webhook Alerts
        </h2>
        <div className="rounded-lg k-panel p-4 space-y-3.5">
          <div className="flex items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <Bell className="w-4 h-4 text-[var(--k-text-muted)]" />
              <div>
                <div className="text-[13px] font-medium">Discord, Slack, ntfy, or JSON</div>
                <div className="text-xs text-[var(--k-text-muted)]">
                  Send real-time notifications for fleet and security events.
                </div>
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={webhook.enabled}
              aria-label="Enable Webhook Alerts"
              onClick={() => setWebhook({ ...webhook, enabled: !webhook.enabled })}
              data-checked={webhook.enabled ? 'true' : 'false'}
              className="k-switch"
            >
              <span className="k-switch-thumb" />
            </button>
          </div>

          <form onSubmit={handleSaveWebhook} className="space-y-3">
            <input
              type="url"
              value={webhook.url}
              onChange={(e) => setWebhook({ ...webhook, url: e.target.value })}
              placeholder="https://discord.com/api/webhooks/... or https://ntfy.sh/topic"
              className="w-full px-3 py-2 rounded-md k-input font-mono text-xs"
            />
            <div className="flex flex-wrap gap-x-4 gap-y-2 text-xs pt-0.5">
              {(
                [
                  ['agent_offline', 'Device Offline'],
                  ['agent_online', 'Device Online'],
                  ['session_started', 'Session Started'],
                  ['login_failed', 'Failed Login / 2FA'],
                  ['patch_completed', 'Patching Completed'],
                  ['alert_triggered', 'Alert Triggered'],
                  ['alert_resolved', 'Alert Resolved'],
                  ['job_failed', 'Scheduled Job Failed'],
                ] as const
              ).map(([key, label]) => (
                <label
                  key={key}
                  className="inline-flex items-center gap-1.5 text-[var(--k-text-muted)] hover:text-[var(--k-text)] cursor-pointer"
                >
                  <input
                    type="checkbox"
                    checked={Boolean(webhook.events[key])}
                    onChange={(e) =>
                      setWebhook({
                        ...webhook,
                        events: { ...webhook.events, [key]: e.target.checked },
                      })
                    }
                    className="accent-[var(--k-accent)]"
                  />
                  <span>{label}</span>
                </label>
              ))}
            </div>
            <div className="flex flex-wrap items-center gap-2 pt-1">
              <button
                type="submit"
                disabled={webhookSaving}
                className="px-3.5 py-1.5 rounded-md k-btn-primary font-medium text-xs"
              >
                {webhookSaving ? 'Saving…' : 'Save Webhook'}
              </button>
              <button
                type="button"
                onClick={handleTestWebhook}
                disabled={webhookTesting}
                className="px-3 py-1.5 rounded-md k-btn-secondary font-medium text-xs inline-flex items-center gap-1.5"
              >
                <Send className="w-3.5 h-3.5" />
                {webhookTesting ? 'Sending…' : 'Send Test Alert'}
              </button>
            </div>
          </form>
        </div>
      </section>

      {role === 'admin' && (
        <>
          <TeamAndBrandingSection
            currentUsername={username}
            onBrandingUpdated={onBrandingUpdated}
            onToast={onToast}
          />
          <SecurityPlatformSection isAdmin />
        </>
      )}
      </div>
    </div>
  );
};
