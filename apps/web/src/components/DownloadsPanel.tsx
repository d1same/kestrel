import React, { useEffect, useState } from 'react';
import {
  Download,
  Upload,
  Monitor,
  Laptop,
  Smartphone,
  Terminal,
  Copy,
  Check,
  RefreshCw,
  Server,
  LifeBuoy,
  ChevronDown,
  ChevronRight,
  KeyRound,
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

type RoleGroup = 'console' | 'agent' | 'quicksupport' | 'portable';

const ARTIFACT_UI: Record<
  string,
  {
    group: RoleGroup;
    title: string;
    subtitle: string;
    icon: React.ComponentType<{ className?: string }>;
  }
> = {
  'console-win-setup': {
    group: 'console',
    title: 'Windows Console',
    subtitle: 'Desktop app for your Windows PC or laptop',
    icon: Monitor,
  },
  'console-macos-dmg': {
    group: 'console',
    title: 'macOS Console',
    subtitle: 'Desktop app for your Mac (.dmg)',
    icon: Laptop,
  },
  'console-android-apk': {
    group: 'console',
    title: 'Android App',
    subtitle: 'Control your computers from your phone (.apk)',
    icon: Smartphone,
  },
  'agent-win-setup': {
    group: 'agent',
    title: 'Windows Host Agent',
    subtitle: 'Background service + tray settings + auto-updates',
    icon: Server,
  },
  'agent-linux-deb': {
    group: 'agent',
    title: 'Linux Host Agent',
    subtitle: 'Debian / Ubuntu systemd package (.deb)',
    icon: Terminal,
  },
  'quicksupport-win': {
    group: 'quicksupport',
    title: 'Quick Support (Windows)',
    subtitle: 'Single file, zero install — shows a 6-digit code',
    icon: LifeBuoy,
  },
  'console-win-portable': {
    group: 'portable',
    title: 'Console (Portable .exe)',
    subtitle: 'Standalone Windows viewer, no installer',
    icon: Package,
  },
  'agent-win-portable': {
    group: 'portable',
    title: 'Host Agent (Portable .exe)',
    subtitle: 'Raw Windows agent binary',
    icon: Package,
  },
  'agent-macos-bin': {
    group: 'portable',
    title: 'Host Agent (macOS Binary)',
    subtitle: 'Used by the macOS .sh setup script',
    icon: Package,
  },
  'agent-linux-bin': {
    group: 'portable',
    title: 'Host Agent (Linux Binary)',
    subtitle: 'Used by the Linux .sh setup script',
    icon: Package,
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
  const [showAdvanced, setShowAdvanced] = useState(false);

  const load = () => {
    setLoading(true);
    api
      .listDownloads()
      .then(setArtifacts)
      .catch((e) => onToast(e instanceof Error ? e.message : 'Unable to load installers'))
      .finally(() => setLoading(false));
  };

  useEffect(() => {
    load();
  }, []);

  const handleBulkUpload = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const known = new Set(artifacts.map((a) => a.filename));
    const matched = Array.from(files).filter((f) => known.has(f.name));
    if (matched.length === 0) {
      onToast('No matching installer filenames selected');
      return;
    }
    let okCount = 0;
    let lastError = '';
    const token = getAuthToken();
    for (const file of matched) {
      setUploading(file.name);
      try {
        const res = await fetch(`/api/downloads/upload/${encodeURIComponent(file.name)}`, {
          method: 'POST',
          headers: token ? { Authorization: `Bearer ${token}` } : {},
          body: file,
        });
        if (res.ok) {
          okCount += 1;
        } else {
          const err = await res.json().catch(() => ({}));
          lastError = err.error || `HTTP ${res.status}`;
        }
      } catch (e) {
        lastError = e instanceof Error ? e.message : 'Network error';
      }
    }
    setUploading(null);
    onToast(
      okCount === matched.length
        ? `Uploaded ${okCount} of ${matched.length} files`
        : `Uploaded ${okCount} of ${matched.length} files (${lastError || 'some failed'})`
    );
    load();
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

  const handleSyncBundled = async () => {
    setSyncing(true);
    try {
      const r = await api.syncBundledDownloads(true);
      onToast(
        r.bundled_available === 0
          ? 'No bundled installers in this build'
          : `Synced ${r.bundled_available} installers`
      );
      load();
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Unable to sync installers');
    } finally {
      setSyncing(false);
    }
  };

  const baseUrl = buildPublicBaseUrl(publicUrl);
  const wsUrl = buildAgentWsUrl(publicUrl);
  const unixCmd = `kestrel-agent --server "${wsUrl}" --token "${enrollToken || '<ENROLL_TOKEN>'}"`;

  const triggerDownload = async (url: string, withTicket = false) => {
    let target = url;
    if (withTicket) {
      try {
        const { ticket } = await api.createDownloadTicket();
        target = `${url}${url.includes('?') ? '&' : '?'}ticket=${encodeURIComponent(ticket)}`;
      } catch {
        // Fall back to direct download if ticket endpoint unavailable
      }
    }
    const a = document.createElement('a');
    a.href = target;
    document.body.appendChild(a);
    a.click();
    a.remove();
  };

  const handleCopyPs1 = async () => {
    try {
      const { ticket } = await api.createDownloadTicket();
      const cmd = `irm "${baseUrl}/api/downloads/kestrel-install-windows.ps1?ticket=${ticket}" | iex`;
      await doCopy('win1', cmd, 'PowerShell one-liner (valid 90s)');
    } catch {
      onToast('Could not generate one-time download ticket');
    }
  };

  const doCopy = async (id: string, text: string, label: string) => {
    if (await copyText(text)) {
      setCopiedId(id);
      onToast(`${label} copied`);
      setTimeout(() => setCopiedId(null), 1800);
    }
  };

  const byGroup = (group: RoleGroup) =>
    artifacts.filter((a) => (ARTIFACT_UI[a.id]?.group ?? 'portable') === group);

  const renderCard = (a: DownloadArtifact, compact = false) => {
    const ui = ARTIFACT_UI[a.id];
    const Icon = ui?.icon ?? Package;
    return (
      <div
        key={a.id}
        className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-col justify-between gap-3.5"
      >
        <div className="flex items-start gap-3">
          <div className="w-9 h-9 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0">
            <Icon className="w-4 h-4 text-[var(--k-text)]" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-2">
              <h3 className="text-sm font-semibold truncate">{ui?.title ?? a.label}</h3>
              <span className="text-[11px] font-mono text-[var(--k-text-subtle)] shrink-0">
                {a.available ? formatBytes(a.size_bytes) : 'Pending'}
              </span>
            </div>
            <p className="text-xs text-[var(--k-text-muted)] mt-0.5 leading-snug">
              {ui?.subtitle ?? a.description}
            </p>
          </div>
        </div>

        <div className="flex gap-1.5">
          {a.available ? (
            <button
              type="button"
              onClick={() =>
                void triggerDownload(
                  a.download_url,
                  a.id === 'agent-win-setup' || a.id === 'agent-win-portable'
                )
              }
              className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
            >
              <Download className="w-3.5 h-3.5" />
              Download
            </button>
          ) : (
            <div className="flex-1 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs text-[var(--k-text-subtle)] text-center">
              Not available yet
            </div>
          )}
          {compact && (
            <label
              className="px-2.5 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 cursor-pointer shrink-0"
              title={`Replace ${a.filename}`}
            >
              <Upload className="w-3.5 h-3.5" />
              {uploading === a.filename ? '…' : 'Upload'}
              <input
                type="file"
                className="hidden"
                onChange={(e) => {
                  handleUploadBin(a.filename, e.target.files?.[0]);
                  e.target.value = '';
                }}
              />
            </label>
          )}
        </div>
      </div>
    );
  };

  return (
    <div className="space-y-7 max-w-5xl">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="text-base font-semibold">Apps &amp; Installers</h1>
          <p className="text-xs text-[var(--k-text-muted)]">
            Pick Console for devices you connect from, or Host Agent for computers you connect to.
          </p>
        </div>
        <button
          onClick={load}
          className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium"
        >
          <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
          Refresh
        </button>
      </div>

      {/* 1. CONSOLE */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <Monitor className="w-4 h-4 text-[var(--k-text-muted)]" />
          <h2 className="text-sm font-semibold">1. Console</h2>
          <span className="text-xs text-[var(--k-text-muted)]">— install where you connect FROM</span>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
          {byGroup('console').map((a) => renderCard(a))}
        </div>
      </section>

      {/* 2. HOST AGENT */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <Server className="w-4 h-4 text-[var(--k-text-muted)]" />
          <h2 className="text-sm font-semibold">2. Host Agent</h2>
          <span className="text-xs text-[var(--k-text-muted)]">— install on computers you connect TO (24/7)</span>
        </div>

        {/* Auto-Configured Notice + Optional Copy Credentials */}
        <div className="p-3 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-wrap items-center justify-between gap-2.5">
          <div className="flex items-center gap-2 text-xs text-[var(--k-text-muted)]">
            <KeyRound className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
            <span>
              <strong className="text-[var(--k-text)]">Auto-configured:</strong> Windows downloads automatically include your server URL &amp; token.
            </span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <button
              onClick={() => doCopy('srv-url', baseUrl, 'Server URL')}
              className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              {copiedId === 'srv-url' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              Copy URL
            </button>
            <button
              onClick={() => doCopy('enr-tok', enrollToken || '', 'Enrollment Token')}
              disabled={!enrollToken}
              className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5 disabled:opacity-50"
            >
              {copiedId === 'enr-tok' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              Copy Token
            </button>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          {byGroup('agent').map((a) => renderCard(a))}
        </div>

        {/* Clean 1-Line Script Bar */}
        <div className="p-3 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs text-[var(--k-text-muted)] inline-flex items-center gap-1.5">
            <Terminal className="w-3.5 h-3.5" />
            One-click install scripts:
          </span>
          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              onClick={() => void triggerDownload('/api/downloads/kestrel-install-macos.sh', true)}
              className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
            >
              <Download className="w-3 h-3" />
              macOS
            </button>
            <button
              type="button"
              onClick={() => void triggerDownload('/api/downloads/kestrel-install-linux.sh', true)}
              className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
            >
              <Download className="w-3 h-3" />
              Linux
            </button>
            <button
              type="button"
              onClick={() => void triggerDownload('/api/downloads/kestrel-install-windows.ps1', true)}
              className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
            >
              <Download className="w-3 h-3" />
              PowerShell
            </button>
            <button
              type="button"
              onClick={() => void handleCopyPs1()}
              className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
            >
              {copiedId === 'win1' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
              Copy PS1
            </button>
            <button
              type="button"
              onClick={() => doCopy('unix', unixCmd, 'CLI command')}
              className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1"
            >
              {copiedId === 'unix' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
              Copy CLI
            </button>
          </div>
        </div>
      </section>

      {/* 3. QUICK SUPPORT */}
      <section className="space-y-3">
        <div className="flex items-center gap-2">
          <LifeBuoy className="w-4 h-4 text-[var(--k-text-muted)]" />
          <h2 className="text-sm font-semibold">3. Quick Support</h2>
          <span className="text-xs text-[var(--k-text-muted)]">— one-time help for friends &amp; family</span>
        </div>
        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          {byGroup('quicksupport').map((a) => renderCard(a))}
        </div>
      </section>

      {/* COLLAPSIBLE ADVANCED */}
      <section className="pt-1 border-t border-[var(--k-border)]">
        <button
          onClick={() => setShowAdvanced((v) => !v)}
          className="inline-flex items-center gap-1.5 text-xs font-medium text-[var(--k-text-muted)] hover:text-[var(--k-text)] transition pt-3"
        >
          {showAdvanced ? <ChevronDown className="w-4 h-4" /> : <ChevronRight className="w-4 h-4" />}
          Advanced: Portable Binaries &amp; Custom Uploads
        </button>

        {showAdvanced && (
          <div className="space-y-3 mt-3">
            <div className="flex flex-wrap items-center gap-2">
              <label className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium cursor-pointer">
                <Upload className="w-3.5 h-3.5" />
                {uploading ? `Uploading ${uploading}…` : 'Upload custom / signed'}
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
              >
                <RefreshCw className={`w-3.5 h-3.5 ${syncing ? 'animate-spin' : ''}`} />
                Sync bundled installers
              </button>
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
              {byGroup('portable').map((a) => renderCard(a, true))}
            </div>
          </div>
        )}
      </section>
    </div>
  );
};
