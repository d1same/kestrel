import React, { useEffect, useState } from 'react';
import {
  Download,
  Upload,
  Monitor,
  Smartphone,
  Terminal,
  Copy,
  Check,
  ShieldCheck,
  RefreshCw,
  Server,
  LifeBuoy,
  Package,
} from 'lucide-react';
import { api, getAuthToken } from '../lib/api';
import { buildAgentWsUrl, buildPublicBaseUrl, copyText, formatBytes } from '../lib/clipboard';
import { DownloadArtifact } from '../lib/types';

interface DownloadsPanelProps {
  publicUrl?: string | null;
  enrollToken: string | null;
  onToast: (msg: string) => void;
}

type RoleGroup = 'bundle' | 'console' | 'agent' | 'quicksupport';

const ARTIFACT_META: Record<
  string,
  { group: RoleGroup; roleLabel: string; installOn: string }
> = {
  'setup-win': {
    group: 'bundle',
    roleLabel: 'All-in-One',
    installOn: 'Pick Console, Agent, or Quick Support during setup',
  },
  'dmg-macos': {
    group: 'bundle',
    roleLabel: 'Console + Agent',
    installOn: 'Install on your Mac',
  },
  'desktop-win': {
    group: 'console',
    roleLabel: 'Console',
    installOn: 'Run on the Windows PC you control FROM',
  },
  'android-apk': {
    group: 'console',
    roleLabel: 'Mobile Console',
    installOn: 'Install on the Android phone you control FROM',
  },
  'deb-linux': {
    group: 'agent',
    roleLabel: 'Host Agent',
    installOn: 'Install on a Linux PC/server you want to control',
  },
  'agent-win': {
    group: 'agent',
    roleLabel: 'Host Agent',
    installOn: 'Run on a Windows PC you want to access anytime',
  },
  'agent-macos': {
    group: 'agent',
    roleLabel: 'Host Agent',
    installOn: 'Run on a Mac you want to access anytime',
  },
  'agent-linux': {
    group: 'agent',
    roleLabel: 'Host Agent',
    installOn: 'Run on a Linux machine you want to access anytime',
  },
  'quicksupport-win': {
    group: 'quicksupport',
    roleLabel: 'Quick Support',
    installOn: 'Send to a friend or family member needing 1-time help',
  },
};

export const DownloadsPanel: React.FC<DownloadsPanelProps> = ({
  publicUrl,
  enrollToken,
  onToast,
}) => {
  const [artifacts, setArtifacts] = useState<DownloadArtifact[]>([]);
  const [loading, setLoading] = useState(true);
  const [uploading, setUploading] = useState<string | null>(null);
  const [syncing, setSyncing] = useState(false);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const handleBulkUpload = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const known = new Set(artifacts.map((a) => a.filename));
    const matched = Array.from(files).filter((f) => known.has(f.name));
    if (matched.length === 0) {
      onToast('No matching installer filenames selected');
      return;
    }
    let okCount = 0;
    const token = getAuthToken();
    for (const file of matched) {
      setUploading(file.name);
      try {
        const res = await fetch(`/api/downloads/upload/${encodeURIComponent(file.name)}`, {
          method: 'POST',
          headers: token ? { Authorization: `Bearer ${token}` } : {},
          body: file,
        });
        if (res.ok) okCount += 1;
      } catch {
        // continue uploading remaining files
      }
    }
    setUploading(null);
    onToast(`Uploaded ${okCount} of ${matched.length} installers`);
    load();
  };

  const handleSyncBundled = async () => {
    setSyncing(true);
    try {
      const r = await api.syncBundledDownloads(true);
      if (r.bundled_available === 0) {
        onToast('No bundled installers found in this container build');
      } else {
        onToast(
          `Synced ${r.bundled_available} bundled installers (${r.installed} installed, ${r.updated} updated, ${r.up_to_date} current)`
        );
      }
      load();
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Unable to sync bundled installers');
    } finally {
      setSyncing(false);
    }
  };

  const handleUploadBin = async (filename: string, file: File | undefined) => {
    if (!file) return;
    setUploading(filename);
    try {
      const token = getAuthToken();
      const res = await fetch(`/api/downloads/upload/${encodeURIComponent(filename)}`, {
        method: 'POST',
        headers: token ? { Authorization: `Bearer ${token}` } : {},
        body: file,
      });
      if (!res.ok) {
        const err = await res.json().catch(() => ({}));
        throw new Error(err.error || `HTTP ${res.status}`);
      }
      onToast(`Uploaded ${filename}`);
      load();
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Unable to upload file');
    } finally {
      setUploading(null);
    }
  };

  const load = () => {
    setLoading(true);
    api
      .listDownloads()
      .then(setArtifacts)
      .catch(() => {})
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    load();
  }, []);

  const baseUrl = buildPublicBaseUrl(publicUrl);
  const wsUrl = buildAgentWsUrl(publicUrl);
  const tok = getAuthToken() || '';
  const winInstallUrl = `/api/downloads/kestrel-install-windows.ps1?token=${encodeURIComponent(tok)}`;
  const winOneLiner = `irm "${baseUrl}/api/downloads/kestrel-install-windows.ps1?token=${tok}" | iex`;
  const unixCmd = `kestrel-agent --server "${wsUrl}" --token "${enrollToken || '<ENROLL_TOKEN>'}"`;

  const doCopy = async (id: string, text: string, label: string) => {
    if (await copyText(text)) {
      setCopiedId(id);
      onToast(`${label} copied`);
      setTimeout(() => setCopiedId(null), 1800);
    }
  };

  const byGroup = (group: RoleGroup) =>
    artifacts.filter((a) => (ARTIFACT_META[a.id]?.group ?? 'agent') === group);

  const renderCard = (a: DownloadArtifact) => {
    const meta = ARTIFACT_META[a.id];
    return (
      <div
        key={a.id}
        className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-col justify-between gap-3"
      >
        <div className="space-y-1.5">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 flex-wrap">
              <span className="text-[11px] font-mono px-2 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)]">
                {a.platform}
              </span>
              {meta && (
                <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] text-[var(--k-text)] border border-[var(--k-border)]">
                  {meta.roleLabel}
                </span>
              )}
              {a.available && a.source === 'bundled' && (
                <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-emerald-500/10 text-emerald-500 border border-emerald-500/20">
                  Auto-Synced
                </span>
              )}
              {a.available && a.source === 'custom' && (
                <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-amber-500/10 text-amber-500 border border-amber-500/20">
                  {a.bundled_update_available ? 'Custom (Update ready)' : 'Custom'}
                </span>
              )}
            </div>
            <span
              className={`text-[11px] font-medium shrink-0 ${
                a.available ? 'text-emerald-500' : 'text-[var(--k-text-subtle)]'
              }`}
            >
              {a.available ? formatBytes(a.size_bytes) : 'Not in /bins'}
            </span>
          </div>

          <h3 className="text-sm font-semibold">{a.label}</h3>
          <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">{a.description}</p>
          {meta && (
            <p className="text-[11px] text-[var(--k-text-subtle)]">
              <span className="font-medium text-[var(--k-text-muted)]">Where to use:</span>{' '}
              {meta.installOn}
            </p>
          )}
          {a.sha256 && (
            <div
              className="font-mono text-[10px] text-[var(--k-text-subtle)] truncate pt-0.5"
              title={`SHA-256: ${a.sha256}`}
            >
              {a.filename} • SHA256 {a.sha256.slice(0, 14)}…
            </div>
          )}
        </div>

        <div className="flex gap-1.5">
          {a.available ? (
            <a
              href={a.download_url}
              className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
            >
              <Download className="w-3.5 h-3.5" />
              Download
            </a>
          ) : (
            <div className="flex-1 py-2 px-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-[11px] text-[var(--k-text-subtle)] text-center font-mono truncate">
              Not available yet
            </div>
          )}
          <label
            className="px-3 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 cursor-pointer shrink-0"
            title={`Upload a custom or signed ${a.filename}`}
          >
            <Upload className="w-3.5 h-3.5" />
            {uploading === a.filename ? '…' : a.available ? 'Replace' : 'Upload'}
            <input
              type="file"
              className="hidden"
              onChange={(e) => {
                handleUploadBin(a.filename, e.target.files?.[0]);
                e.target.value = '';
              }}
            />
          </label>
        </div>
      </div>
    );
  };

  return (
    <div className="space-y-6">
      {/* Page Header */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="text-base font-semibold">Apps &amp; Installers</h1>
          <p className="text-xs text-[var(--k-text-muted)]">
            Every installer updates automatically when you update Kestrel Server. Pick the role below for each device.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <label className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium cursor-pointer">
            <Upload className="w-3.5 h-3.5" />
            {uploading ? `Uploading ${uploading}…` : 'Upload custom'}
            <input
              type="file"
              multiple
              className="hidden"
              onChange={(e) => {
                handleBulkUpload(e.target.files);
                e.target.value = '';
              }}
            />
          </label>
          <button
            onClick={handleSyncBundled}
            disabled={syncing}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium disabled:opacity-50"
            title="Restore all installers bundled inside this Kestrel Server version"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${syncing ? 'animate-spin' : ''}`} />
            Sync bundled
          </button>
          <button
            onClick={load}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
            Refresh
          </button>
        </div>
      </div>

      {/* Plain-English Role Guide */}
      <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
        <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-1">
          <div className="flex items-center gap-2 text-xs font-semibold">
            <Monitor className="w-4 h-4 text-[var(--k-text-muted)]" />
            1. Console (Viewer)
          </div>
          <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">
            <strong>Install on the device you sit at</strong> (laptop, PC, or Android phone) to view and control your remote computers. Or just use any web browser—no install required.
          </p>
        </div>

        <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-1">
          <div className="flex items-center gap-2 text-xs font-semibold">
            <Server className="w-4 h-4 text-[var(--k-text-muted)]" />
            2. Host Agent (Unattended)
          </div>
          <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">
            <strong>Install on your own computers you want to reach 24/7.</strong> Runs quietly in the background (~20 MB RAM) and connects outbound over HTTPS with zero open router ports.
          </p>
        </div>

        <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-1">
          <div className="flex items-center gap-2 text-xs font-semibold">
            <LifeBuoy className="w-4 h-4 text-[var(--k-text-muted)]" />
            3. Quick Support (One-Time Help)
          </div>
          <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">
            <strong>Send to friends or family when helping them.</strong> No install needed. They share a 6-digit code, toggle what you can control, and can hit Disconnect anytime.
          </p>
        </div>
      </div>

      {/* Section 1: All-in-One Guided Installers */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <Package className="w-4 h-4 text-[var(--k-text-muted)]" />
          <div>
            <h2 className="text-sm font-semibold">All-in-One Installers (Recommended)</h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Best for setting up a new Windows or Mac computer with shortcuts and guided choices.
            </p>
          </div>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3.5">
          {byGroup('bundle').map(renderCard)}
        </div>
      </section>

      {/* Section 2: Console / Viewer Apps */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <Smartphone className="w-4 h-4 text-[var(--k-text-muted)]" />
          <div>
            <h2 className="text-sm font-semibold">Console Apps — Control Your Devices From Here</h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Put these on the PC or Android phone you carry with you. You can also open{' '}
              <span className="font-mono text-[var(--k-text)]">{baseUrl}</span> in Chrome on Android and tap{' '}
              <strong>Install app</strong> for a zero-APK PWA.
            </p>
          </div>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3.5">
          {byGroup('console').map(renderCard)}
        </div>
        <div className="flex items-center gap-2 text-[11px] text-emerald-500 px-1">
          <ShieldCheck className="w-3.5 h-3.5 shrink-0" />
          <span>Zero tracking • Connects over Pangolin, Tailscale/WireGuard VPN, or LAN with end-to-end encryption</span>
        </div>
      </section>

      {/* Section 3: Unattended Host Agents */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <Server className="w-4 h-4 text-[var(--k-text-muted)]" />
          <div>
            <h2 className="text-sm font-semibold">Host Agents — Access Your Computers Anytime (24/7)</h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Install on every Windows, Mac, or Linux machine you want listed in your Devices dashboard.
            </p>
          </div>
        </div>

        {/* 1-Click Auto-Start Setup Scripts */}
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h3 className="text-xs font-semibold flex items-center gap-1.5">
                <Terminal className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
                1-Click Unattended Setup Scripts (Pre-Configured For This Server)
              </h3>
              <p className="text-[11px] text-[var(--k-text-muted)]">
                Downloads the Host Agent, embeds your enrollment token, and registers auto-start at login/boot.
              </p>
            </div>
            <div className="flex flex-wrap gap-2">
              <a
                href={winInstallUrl}
                className="px-3 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs inline-flex items-center gap-1.5"
              >
                <Download className="w-3.5 h-3.5" />
                Windows (.ps1)
              </a>
              <button
                onClick={() => doCopy('win1', winOneLiner, 'Windows PowerShell command')}
                className="px-3 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
              >
                {copiedId === 'win1' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
                Copy PowerShell command
              </button>
              <a
                href={`/api/downloads/kestrel-install-macos.sh?token=${encodeURIComponent(tok)}`}
                className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
              >
                <Download className="w-3 h-3" />
                macOS (.sh)
              </a>
              <a
                href={`/api/downloads/kestrel-install-linux.sh?token=${encodeURIComponent(tok)}`}
                className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
              >
                <Download className="w-3 h-3" />
                Linux (.sh)
              </a>
              <button
                onClick={() => doCopy('unix', unixCmd, 'Manual CLI command')}
                className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
              >
                {copiedId === 'unix' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                Copy CLI
              </button>
            </div>
          </div>
          <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] break-all">
            {unixCmd}
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-4 gap-3.5">
          {byGroup('agent').map(renderCard)}
        </div>
      </section>

      {/* Section 4: Friends & Family Quick Support */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <LifeBuoy className="w-4 h-4 text-[var(--k-text-muted)]" />
          <div>
            <h2 className="text-sm font-semibold">Friends &amp; Family Quick Support — Temporary One-Time Help</h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Best way: click <strong>Create Support Link</strong> in the top bar to send a temporary link. Or download the standalone helper directly below.
            </p>
          </div>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3.5">
          {byGroup('quicksupport').map(renderCard)}
        </div>
      </section>
    </div>
  );
};
