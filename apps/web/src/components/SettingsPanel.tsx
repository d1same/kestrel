import React, { useEffect, useState } from 'react';
import QRCode from 'qrcode';
import {
  ShieldCheck,
  KeyRound,
  Lock,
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
import { AuthSessionView, WebhookConfig } from '../lib/types';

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
              Revoke All Others &amp; Trusted 2FA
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

        {/* Webhook Alerts (Discord / Slack / ntfy / Generic) */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3 lg:col-span-2">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Bell className="w-4 h-4 text-[var(--k-text-muted)]" />
              <h2 className="text-sm font-semibold">Webhook Alerts (Discord / Slack / ntfy)</h2>
            </div>
            <label className="inline-flex items-center gap-2 text-xs cursor-pointer">
              <input
                type="checkbox"
                checked={webhook.enabled}
                onChange={(e) => setWebhook({ ...webhook, enabled: e.target.checked })}
              />
              <span>{webhook.enabled ? 'Enabled' : 'Disabled'}</span>
            </label>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Automatically notifies your Discord, Slack, self-hosted ntfy, or generic JSON webhook on fleet and security events.
          </p>
          <form onSubmit={handleSaveWebhook} className="space-y-3">
            <input
              type="url"
              value={webhook.url}
              onChange={(e) => setWebhook({ ...webhook, url: e.target.value })}
              placeholder="https://discord.com/api/webhooks/... or https://ntfy.sh/your-topic"
              className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs"
            />
            <div className="flex flex-wrap gap-3 text-xs">
              {(
                [
                  ['agent_offline', 'Device Offline'],
                  ['agent_online', 'Device Online'],
                  ['session_started', 'Session Started'],
                  ['login_failed', 'Failed Login / 2FA'],
                  ['patch_completed', 'Patching Completed'],
                ] as const
              ).map(([key, label]) => (
                <label
                  key={key}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] cursor-pointer"
                >
                  <input
                    type="checkbox"
                    checked={webhook.events[key]}
                    onChange={(e) =>
                      setWebhook({
                        ...webhook,
                        events: { ...webhook.events, [key]: e.target.checked },
                      })
                    }
                  />
                  <span>{label}</span>
                </label>
              ))}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="submit"
                disabled={webhookSaving}
                className="px-3.5 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs"
              >
                {webhookSaving ? 'Saving…' : 'Save Webhook'}
              </button>
              <button
                type="button"
                onClick={handleTestWebhook}
                disabled={webhookTesting}
                className="px-3 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] font-medium text-xs inline-flex items-center gap-1.5"
              >
                <Send className="w-3.5 h-3.5" />
                {webhookTesting ? 'Sending…' : 'Send Test Alert'}
              </button>
            </div>
          </form>
        </div>
      </div>
    </div>
  );
};
