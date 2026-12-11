import React, { useEffect, useState } from 'react';
import {
  Download,
  Upload,
  Monitor,
  Terminal,
  Copy,
  Check,
  ShieldCheck,
  RefreshCw,
  Server,
  LifeBuoy,
  ChevronDown,
  ChevronRight,
  KeyRound,
} from 'lucide-react';
import { api, getAuthToken } from '../lib/api';
import { buildAgentWsUrl, buildPublicBaseUrl, copyText, formatBytes } from '../lib/clipboard';
import { DownloadArtifact } from '../lib/types';

interface DownloadsPanelProps {
  publicUrl?: string | null;
  enrollToken: string | null;
  onToast: (msg: string) => void;
}

type RoleGroup = 'console' | 'agent' | 'quicksupport' | 'portable';

const ARTIFACT_META: Record<
  string,
  { group: RoleGroup; badge: string; installOn: string }
> = {
  'console-win-setup': {
    group: 'console',
    badge: 'Windows Installer',
    installOn: 'Install on your main Windows PC or laptop',
  },
  'console-macos-dmg': {
    group: 'console',
    badge: 'macOS Installer',
    installOn: 'Install on your Mac',
  },
  'console-android-apk': {
    group: 'console',
    badge: 'Android App',
    installOn: 'Install on your Android phone',
  },
  'agent-win-setup': {
    group: 'agent',
    badge: 'Windows Installer',
    installOn: 'Install on any Windows PC you want to access 24/7',
  },
  'agent-linux-deb': {
    group: 'agent',
    badge: 'Linux Package',
    installOn: 'Install on any Debian/Ubuntu PC or server',
  },
  'quicksupport-win': {
    group: 'quicksupport',
    badge: 'Single File • Zero Install',
    installOn: 'Send to a friend or family member needing 1-time help',
  },
  'console-win-portable': {
    group: 'portable',
    badge: 'Portable Console',
    installOn: 'No-install standalone Windows Console binary',
  },
  'agent-win-portable': {
    group: 'portable',
    badge: 'Portable Agent',
    installOn: 'Raw Windows agent binary (used by .ps1 scripts)',
  },
  'agent-macos-bin': {
    group: 'portable',
    badge: 'macOS Agent Binary',
    installOn: 'Raw macOS agent binary (used by macOS .sh script)',
  },
  'agent-linux-bin': {
    group: 'portable',
    badge: 'Linux Agent Binary',
    installOn: 'Raw Linux agent binary (used by Linux .sh script)',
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
  const [showPortable, setShowPortable] = useState(false);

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
        // continue remaining uploads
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
        onToast('No bundled installers found in this build');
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
    artifacts.filter((a) => (ARTIFACT_META[a.id]?.group ?? 'portable') === group);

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
                  {meta.badge}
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
              <span className="font-medium text-[var(--k-text-muted)]">Install on:</span>{' '}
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
            title={`Upload a custom or code-signed ${a.filename}`}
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
    <div className="space-y-7">
      {/* Header */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="text-base font-semibold">Apps &amp; Installers</h1>
          <p className="text-xs text-[var(--k-text-muted)]">
            Separate installers by purpose — Console (connect FROM), Host Agent (connect TO 24/7), and Quick Support (1-time help). All update automatically with Kestrel Server.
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
            title="Restore all installers bundled inside this Kestrel Server image"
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

      {/* SECTION 1: CONSOLE (WHERE YOU CONNECT FROM) */}
      <section className="space-y-3">
        <div className="flex items-start gap-2.5 pb-1 border-b border-[var(--k-border)]">
          <div className="w-7 h-7 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0 mt-0.5">
            <Monitor className="w-4 h-4 text-[var(--k-text)]" />
          </div>
          <div>
            <h2 className="text-sm font-semibold">
              1. Kestrel Console — Install on the PC, Mac, or Phone You Connect FROM
            </h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Open the desktop or mobile app like RustDesk/TeamViewer, sign in once with your Vault password + 2FA, pick any PC, and connect. (No browser tabs required; or open{' '}
              <span className="font-mono text-[var(--k-text)]">{baseUrl}</span> in Chrome on Android → <strong>Install app</strong>.)
            </p>
          </div>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-3 gap-3.5">
          {byGroup('console').map(renderCard)}
        </div>
      </section>

      {/* SECTION 2: HOST AGENT (COMPUTERS YOU CONNECT TO 24/7) */}
      <section className="space-y-3">
        <div className="flex items-start gap-2.5 pb-1 border-b border-[var(--k-border)]">
          <div className="w-7 h-7 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0 mt-0.5">
            <Server className="w-4 h-4 text-[var(--k-text)]" />
          </div>
          <div>
            <h2 className="text-sm font-semibold">
              2. Kestrel Host Agent — Install on Your Computers You Want to Connect TO (24/7)
            </h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Runs silently in the background (~15–20 MB RAM) with a Windows system tray icon for settings, pause/resume, and automatic SHA-256 self-updates straight from this server whenever you update Kestrel Server.
            </p>
          </div>
        </div>

        {/* Ready-to-Paste Credentials Bar for Host Agent Setup Wizard */}
        <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2 text-xs">
            <KeyRound className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
            <span className="text-[var(--k-text-muted)]">
              Paste these into <strong className="text-[var(--k-text)]">Kestrel-HostAgent-Setup.exe</strong> when prompted:
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button
              onClick={() => doCopy('srv-url', baseUrl, 'Server URL')}
              className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              {copiedId === 'srv-url' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              Copy Server URL
              <span className="font-mono text-[10px] text-[var(--k-text-muted)] hidden sm:inline">
                ({baseUrl})
              </span>
            </button>
            <button
              onClick={() => doCopy('enr-tok', enrollToken || '', 'Enrollment Token')}
              disabled={!enrollToken}
              className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5 disabled:opacity-50"
            >
              {copiedId === 'enr-tok' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              Copy Enrollment Token
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-3.5">
          {byGroup('agent').map(renderCard)}
        </div>

        {/* 1-Click Terminal Scripts for Mac / Linux / PowerShell */}
        <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-medium flex items-center gap-1.5 text-[var(--k-text-muted)]">
              <Terminal className="w-3.5 h-3.5" />
              Prefer a 1-click script? (Mac LaunchAgent, Linux systemd, or Windows PowerShell)
            </span>
            <div className="flex flex-wrap items-center gap-1.5">
              <a
                href={`/api/downloads/kestrel-install-macos.sh?token=${encodeURIComponent(tok)}`}
                className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
              >
                <Download className="w-3 h-3" />
                macOS .sh
              </a>
              <a
                href={`/api/downloads/kestrel-install-linux.sh?token=${encodeURIComponent(tok)}`}
                className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
              >
                <Download className="w-3 h-3" />
                Linux .sh
              </a>
              <a
                href={winInstallUrl}
                className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
              >
                <Download className="w-3 h-3" />
                Windows .ps1
              </a>
              <button
                onClick={() => doCopy('win1', winOneLiner, 'PowerShell one-liner')}
                className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
              >
                {copiedId === 'win1' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                Copy PS1
              </button>
              <button
                onClick={() => doCopy('unix', unixCmd, 'Manual CLI command')}
                className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
              >
                {copiedId === 'unix' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                Copy CLI
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* SECTION 3: FRIENDS & FAMILY QUICK SUPPORT (ONE-TIME HELP) */}
      <section className="space-y-3">
        <div className="flex items-start gap-2.5 pb-1 border-b border-[var(--k-border)]">
          <div className="w-7 h-7 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0 mt-0.5">
            <LifeBuoy className="w-4 h-4 text-[var(--k-text)]" />
          </div>
          <div>
            <h2 className="text-sm font-semibold">
              3. Friends &amp; Family Quick Support — One-Time Temporary Help (Zero Install)
            </h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Nothing gets installed on their PC. Easiest way: click <strong>Create Support Link</strong> in the top bar and send them the link — or share the standalone helper below.
            </p>
          </div>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3.5">
          {byGroup('quicksupport').map(renderCard)}
        </div>
        <div className="flex items-center gap-2 text-[11px] text-emerald-500 px-1">
          <ShieldCheck className="w-3.5 h-3.5 shrink-0" />
          <span>End-to-end encrypted (X25519 + AES-256-GCM) • Zero open ports • Works over Pangolin, Tailscale/WireGuard VPN, or LAN</span>
        </div>
      </section>

      {/* COLLAPSIBLE ADVANCED: PORTABLE / RAW BINARIES */}
      <section className="pt-1">
        <button
          onClick={() => setShowPortable((v) => !v)}
          className="inline-flex items-center gap-1.5 text-xs font-medium text-[var(--k-text-muted)] hover:text-[var(--k-text)] transition"
        >
          {showPortable ? <ChevronDown className="w-4 h-4" /> : <ChevronRight className="w-4 h-4" />}
          Portable &amp; Raw Binaries (Advanced — {byGroup('portable').length} files)
        </button>
        {showPortable && (
          <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-4 gap-3.5 mt-3">
            {byGroup('portable').map(renderCard)}
          </div>
        )}
      </section>
    </div>
  );
};
