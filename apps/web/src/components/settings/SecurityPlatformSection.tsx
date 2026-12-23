import React, { useEffect, useState } from 'react';
import { Bot, Check, Copy, KeyRound, Plus, ShieldCheck, Trash2 } from 'lucide-react';
import { api } from '../../lib/api';
import { copyText } from '../../lib/clipboard';
import { ApiTokenRecord, OidcConfig, UserRole } from '../../lib/types';

interface SecurityPlatformSectionProps {
  isAdmin: boolean;
}

export const SecurityPlatformSection: React.FC<SecurityPlatformSectionProps> = ({ isAdmin }) => {
  const [tokens, setTokens] = useState<ApiTokenRecord[]>([]);
  const [newName, setNewName] = useState('');
  const [newRole, setNewRole] = useState<UserRole>('technician');
  const [newGroups, setNewGroups] = useState('');
  const [newExpiryDays, setNewExpiryDays] = useState<number>(90);
  const [createdToken, setCreatedToken] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);

  const [oidc, setOidc] = useState<OidcConfig>({
    enabled: false,
    issuer_url: '',
    client_id: '',
    auto_provision_role: 'viewer',
    passkeys_enabled: false,
  });
  const [savingOidc, setSavingOidc] = useState(false);
  const [passkeys, setPasskeys] = useState<
    Array<{ credential_id: string; username: string; label: string; created_at: string }>
  >([]);
  const [passkeyLabel, setPasskeyLabel] = useState('');
  const [regPasskeyBusy, setRegPasskeyBusy] = useState(false);

  useEffect(() => {
    if (!isAdmin) return;
    api.listApiTokens().then(setTokens).catch(() => {});
    api.getOidcConfig().then(setOidc).catch(() => {});
    api.listPasskeys().then(setPasskeys).catch(() => {});
  }, [isAdmin]);

  const handleRegisterPasskey = async () => {
    if (typeof window === 'undefined' || !window.PublicKeyCredential) {
      setMsg('WebAuthn Passkeys are not supported in this browser context (requires HTTPS or localhost).');
      return;
    }
    setRegPasskeyBusy(true);
    setMsg(null);
    try {
      const begin = await api.registerPasskeyBegin();
      const challengeBytes = new TextEncoder().encode(begin.challenge);
      const userIdBytes = new TextEncoder().encode(begin.username);
      const cred = (await navigator.credentials.create({
        publicKey: {
          challenge: challengeBytes,
          rp: { name: 'Kestrel Remote', id: begin.rp_id },
          user: {
            id: userIdBytes,
            name: begin.username,
            displayName: begin.username,
          },
          pubKeyCredParams: [
            { alg: -7, type: 'public-key' },
            { alg: -257, type: 'public-key' },
          ],
          authenticatorSelection: { userVerification: 'preferred' },
          timeout: 60_000,
        },
      })) as PublicKeyCredential | null;
      if (!cred) {
        setMsg('Passkey registration cancelled.');
        return;
      }
      const resp = cred.response as AuthenticatorAttestationResponse;
      const pkBytes = new Uint8Array(
        resp.getPublicKey?.() ?? resp.attestationObject
      );
      let bin = '';
      for (let i = 0; i < pkBytes.length; i++) bin += String.fromCharCode(pkBytes[i]);
      const saved = await api.registerPasskeyFinish({
        credential_id: cred.id,
        label: passkeyLabel.trim() || 'Hardware Passkey',
        public_key_b64: btoa(bin),
      });
      setPasskeys((prev) => [saved, ...prev]);
      setPasskeyLabel('');
      setMsg(`Registered passkey "${saved.label}" successfully.`);
    } catch (err) {
      setMsg(err instanceof Error ? err.message : 'Passkey registration failed');
    } finally {
      setRegPasskeyBusy(false);
    }
  };

  if (!isAdmin) return null;

  const handleCreateToken = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newName.trim()) return;
    setBusy(true);
    setMsg(null);
    try {
      const allowed_groups = newGroups
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      const res = await api.createApiToken({
        name: newName.trim(),
        role: newRole,
        allowed_groups,
        scopes: ['read', 'mcp'],
        expires_in_days: newExpiryDays > 0 ? newExpiryDays : undefined,
      });
      setCreatedToken(res.token);
      setTokens((prev) => [res.record, ...prev]);
      setNewName('');
      setNewGroups('');
      setMsg('API token created — copy it now, it will not be shown again.');
    } catch (err) {
      setMsg(err instanceof Error ? err.message : 'Failed to create token');
    } finally {
      setBusy(false);
    }
  };

  const handleRevoke = async (id: string) => {
    try {
      await api.revokeApiToken(id);
      setTokens((prev) => prev.filter((t) => t.id !== id));
    } catch (err) {
      setMsg(err instanceof Error ? err.message : 'Revoke failed');
    }
  };

  const handleSaveOidc = async (e: React.FormEvent) => {
    e.preventDefault();
    setSavingOidc(true);
    setMsg(null);
    try {
      const saved = await api.putOidcConfig(oidc);
      setOidc(saved);
      setMsg('Enterprise OIDC & Passkey settings saved.');
    } catch (err) {
      setMsg(err instanceof Error ? err.message : 'Failed to save OIDC settings');
    } finally {
      setSavingOidc(false);
    }
  };

  const origin = typeof window !== 'undefined' ? window.location.origin : 'https://remote.example.com';
  const mcpConfigSnippet = JSON.stringify(
    {
      mcpServers: {
        kestrel: {
          command: 'kestrel-mcp',
          args: ['--server', origin, '--token', createdToken || '<YOUR_KESTREL_API_TOKEN>'],
        },
      },
    },
    null,
    2
  );

  return (
    <div className="space-y-4">
      {/* Scoped API Tokens & Kestrel MCP Server */}
      <div className="k-card rounded-xl p-5 space-y-4">
        <div className="flex items-start justify-between gap-3">
          <div>
            <h2 className="text-sm font-semibold flex items-center gap-2">
              <Bot className="w-4 h-4 text-cyan-400" />
              Scoped API Tokens &amp; Kestrel MCP Server
            </h2>
            <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
              Issue least-privilege <code className="font-mono">ksl_tok_…</code> tokens for CI,
              Terraform, or AI assistants via <code className="font-mono">kestrel-mcp</code> (with
              mandatory human approval for scripts/reboots).
            </p>
          </div>
        </div>

        <form onSubmit={handleCreateToken} className="grid grid-cols-1 md:grid-cols-12 gap-2">
          <input
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder="Token label (e.g. Claude MCP Ops)"
            className="md:col-span-4 px-3 py-1.5 rounded-lg text-xs k-input"
            required
          />
          <select
            value={newRole}
            onChange={(e) => setNewRole(e.target.value as UserRole)}
            className="md:col-span-2 px-2.5 py-1.5 rounded-lg text-xs k-input"
          >
            <option value="viewer">Viewer</option>
            <option value="technician">Technician</option>
            <option value="admin">Admin</option>
          </select>
          <input
            value={newGroups}
            onChange={(e) => setNewGroups(e.target.value)}
            placeholder="Groups (optional, comma-sep)"
            className="md:col-span-3 px-3 py-1.5 rounded-lg text-xs k-input"
          />
          <input
            type="number"
            min={1}
            max={3650}
            value={newExpiryDays}
            onChange={(e) => setNewExpiryDays(Number(e.target.value))}
            title="Expires in days"
            className="md:col-span-1 px-2 py-1.5 rounded-lg text-xs k-input"
          />
          <button
            type="submit"
            disabled={busy}
            className="md:col-span-2 inline-flex items-center justify-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-orange-500 hover:bg-orange-400 text-black disabled:opacity-50"
          >
            <Plus className="w-3.5 h-3.5" /> Create Token
          </button>
        </form>

        {createdToken && (
          <div className="rounded-lg bg-emerald-500/10 border border-emerald-500/30 p-3 space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-xs font-semibold text-emerald-300">
                New Token (shown once):
              </span>
              <button
                type="button"
                onClick={() => {
                  copyText(createdToken);
                  setCopiedId('tok');
                  setTimeout(() => setCopiedId(null), 1600);
                }}
                className="inline-flex items-center gap-1 text-[11px] px-2 py-1 rounded bg-emerald-500/20 text-emerald-200 hover:bg-emerald-500/30"
              >
                {copiedId === 'tok' ? <Check className="w-3 h-3" /> : <Copy className="w-3 h-3" />}
                {copiedId === 'tok' ? 'Copied' : 'Copy Token'}
              </button>
            </div>
            <code className="block text-[11px] font-mono break-all text-emerald-100 bg-black/30 rounded px-2.5 py-1.5">
              {createdToken}
            </code>
          </div>
        )}

        {tokens.length > 0 && (
          <div className="divide-y divide-[var(--k-border)] border border-[var(--k-border)] rounded-lg overflow-hidden">
            {tokens.map((t) => (
              <div
                key={t.id}
                className="flex items-center justify-between gap-3 px-3 py-2 text-xs bg-[var(--k-surface-2)]/40"
              >
                <div className="min-w-0">
                  <div className="font-medium text-[var(--k-text)] flex items-center gap-2">
                    <KeyRound className="w-3.5 h-3.5 text-orange-400 shrink-0" />
                    <span className="truncate">{t.name}</span>
                    <span className="text-[10px] font-mono uppercase px-1.5 py-0.5 rounded bg-white/5 text-[var(--k-text-muted)]">
                      {t.role}
                    </span>
                  </div>
                  <div className="text-[10px] text-[var(--k-text-subtle)] mt-0.5">
                    Created {new Date(t.created_at).toLocaleDateString()}
                    {t.last_used_at ? ` · Last used ${new Date(t.last_used_at).toLocaleString()}` : ' · Never used'}
                    {t.allowed_groups.length > 0 ? ` · Groups: ${t.allowed_groups.join(', ')}` : ''}
                  </div>
                </div>
                <button
                  type="button"
                  onClick={() => handleRevoke(t.id)}
                  className="p-1.5 rounded hover:bg-rose-500/15 text-[var(--k-text-muted)] hover:text-rose-400"
                  title="Revoke token"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                </button>
              </div>
            ))}
          </div>
        )}

        <div className="rounded-lg bg-[var(--k-surface-2)]/60 border border-[var(--k-border)] p-3 space-y-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[11px] font-medium text-[var(--k-text-muted)]">
              MCP Client Configuration (Claude Desktop / Cursor / T3 Code)
            </span>
            <button
              type="button"
              onClick={() => {
                copyText(mcpConfigSnippet);
                setCopiedId('mcp');
                setTimeout(() => setCopiedId(null), 1600);
              }}
              className="inline-flex items-center gap-1 text-[10px] px-2 py-0.5 rounded bg-white/5 hover:bg-white/10 text-[var(--k-text-muted)]"
            >
              {copiedId === 'mcp' ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
              Copy JSON
            </button>
          </div>
          <pre className="text-[10px] font-mono text-[var(--k-text-muted)] overflow-x-auto leading-relaxed">
            {mcpConfigSnippet}
          </pre>
        </div>
      </div>

      {/* Enterprise OIDC & Passkeys */}
      <form onSubmit={handleSaveOidc} className="k-card rounded-xl p-5 space-y-3">
        <div className="flex items-center justify-between">
          <div>
            <h2 className="text-sm font-semibold flex items-center gap-2">
              <ShieldCheck className="w-4 h-4 text-emerald-400" />
              Enterprise Identity (OIDC SSO &amp; Passkeys)
            </h2>
            <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
              Configure OpenID Connect identity providers (Authentik, Authelia, Okta, Entra ID) and
              WebAuthn passkey policy.
            </p>
          </div>
          <label className="inline-flex items-center gap-2 text-xs cursor-pointer">
            <input
              type="checkbox"
              checked={oidc.enabled}
              onChange={(e) => setOidc((p) => ({ ...p, enabled: e.target.checked }))}
              className="accent-orange-500"
            />
            Enable OIDC
          </label>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
          <input
            value={oidc.issuer_url}
            onChange={(e) => setOidc((p) => ({ ...p, issuer_url: e.target.value }))}
            placeholder="OIDC Issuer URL (https://auth.example.com/application/o/kestrel/)"
            className="px-3 py-1.5 rounded-lg text-xs k-input"
          />
          <input
            value={oidc.client_id}
            onChange={(e) => setOidc((p) => ({ ...p, client_id: e.target.value }))}
            placeholder="OIDC Client ID"
            className="px-3 py-1.5 rounded-lg text-xs k-input"
          />
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
          <label className="inline-flex items-center gap-2 text-xs text-[var(--k-text-muted)] cursor-pointer">
            <input
              type="checkbox"
              checked={oidc.passkeys_enabled}
              onChange={(e) => setOidc((p) => ({ ...p, passkeys_enabled: e.target.checked }))}
              className="accent-orange-500"
            />
            Allow WebAuthn Passkeys (FIDO2) for passwordless vault unlock
          </label>
          <button
            type="submit"
            disabled={savingOidc}
            className="px-3.5 py-1.5 rounded-lg text-xs font-medium bg-white/10 hover:bg-white/15 text-[var(--k-text)] disabled:opacity-50"
          >
            {savingOidc ? 'Saving…' : 'Save Identity Config'}
          </button>
        </div>

        {/* Registered WebAuthn Passkeys */}
        <div className="pt-3 border-t border-[var(--k-border)] space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <input
              value={passkeyLabel}
              onChange={(e) => setPasskeyLabel(e.target.value)}
              placeholder="Passkey label (e.g. Windows Hello / YubiKey)"
              className="flex-1 min-w-[200px] px-3 py-1.5 rounded-lg text-xs k-input"
            />
            <button
              type="button"
              disabled={regPasskeyBusy}
              onClick={() => void handleRegisterPasskey()}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-emerald-500/20 hover:bg-emerald-500/30 text-emerald-200 border border-emerald-500/30 disabled:opacity-50"
            >
              <KeyRound className="w-3.5 h-3.5" />
              {regPasskeyBusy ? 'Waiting for Authenticator…' : 'Register Passkey'}
            </button>
          </div>
          {passkeys.length > 0 && (
            <div className="divide-y divide-[var(--k-border)] border border-[var(--k-border)] rounded-lg overflow-hidden">
              {passkeys.map((pk) => (
                <div
                  key={pk.credential_id}
                  className="flex items-center justify-between px-3 py-1.5 text-xs bg-[var(--k-surface-2)]/40"
                >
                  <div>
                    <span className="font-medium text-[var(--k-text)]">{pk.label}</span>
                    <span className="text-[10px] text-[var(--k-text-subtle)] ml-2">
                      Added {new Date(pk.created_at).toLocaleDateString()}
                    </span>
                  </div>
                  <button
                    type="button"
                    onClick={() => {
                      api
                        .deletePasskey(pk.credential_id)
                        .then(() =>
                          setPasskeys((prev) =>
                            prev.filter((x) => x.credential_id !== pk.credential_id)
                          )
                        )
                        .catch(() => {});
                    }}
                    className="p-1 rounded hover:bg-rose-500/15 text-[var(--k-text-muted)] hover:text-rose-400"
                    title="Delete passkey"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>

        {msg && <div className="text-xs text-cyan-300 pt-1">{msg}</div>}
      </form>
    </div>
  );
};
