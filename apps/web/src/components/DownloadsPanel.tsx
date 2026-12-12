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
  Sparkles,
} from 'lucide-react';
import { api, getAuthToken } from '../lib/api';
import { buildAgentWsUrl, buildPublicBaseUrl, copyText, formatBytes } from '../lib/clipboard';
import { DownloadArtifact } from '../lib/types';

interface DownloadsPanelProps {
  publicUrl?: string | null;
  enrollToken: string | null;
  onToast: (msg: string) => void;
}

const ADVANCED_IDS = new Set([
  'console-win-setup',
  'console-macos-dmg',
  'console-android-apk',
  'console-win-portable',
  'console-linux-bin',
  'agent-win-portable',
  'agent-macos-bin',
  'agent-linux-bin',
]);

const ADVANCED_LABELS: Record<
  string,
  { title: string; subtitle: string; icon: React.ComponentType<{ className?: string }> }
> = {
  'console-win-setup': {
    title: 'Windows Console Only',
    subtitle: 'Viewer app without background Host Agent',
    icon: Monitor,
  },
  'console-macos-dmg': {
    title: 'macOS Console Only (.dmg)',
    subtitle: 'Drag-to-Applications viewer without Host Agent',
    icon: Laptop,
  },
  'console-android-apk': {
    title: 'Android App (.apk)',
    subtitle: 'Control your computers from your Android phone',
    icon: Smartphone,
  },
  'console-win-portable': {
    title: 'Console (Portable .exe)',
    subtitle: 'Standalone Windows viewer, no installer',
    icon: Package,
  },
  'console-linux-bin': {
    title: 'Console (Linux Binary)',
    subtitle: 'Used automatically by Linux Full install script',
    icon: Package,
  },
  'agent-win-portable': {
    title: 'Host Agent (Portable .exe)',
    subtitle: 'Raw Windows agent binary',
    icon: Package,
  },
  'agent-macos-bin': {
    title: 'Host Agent (macOS Binary)',
    subtitle: 'Used automatically by macOS install scripts',
    icon: Package,
  },
  'agent-linux-bin': {
    title: 'Host Agent (Linux Binary)',
    subtitle: 'Used automatically by Linux install scripts',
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

  const byId = (id: string) => artifacts.find((a) => a.id === id);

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

  const doCopy = async (id: string, text: string, label: string) => {
    if (await copyText(text)) {
      setCopiedId(id);
      onToast(`${label} copied`);
      setTimeout(() => setCopiedId(null), 1800);
    }
  };

  const handleCopyTicketScript = async (
    id: string,
    filename: string,
    shell: 'bash' | 'ps1',
    label: string
  ) => {
    try {
      const { ticket } = await api.createDownloadTicket();
      const url = `${baseUrl}/api/downloads/${filename}?ticket=${ticket}`;
      const cmd = shell === 'ps1' ? `irm "${url}" | iex` : `curl -fsSL "${url}" | bash`;
      await doCopy(id, cmd, `${label} (valid 90s)`);
    } catch {
      onToast('Could not generate one-time download ticket');
    }
  };

  const fullWin = byId('full-win-setup');
  const agentWin = byId('agent-win-setup');
  const agentLinuxDeb = byId('agent-linux-deb');
  const quickSupportWin = byId('quicksupport-win');
  const macAgentBin = byId('agent-macos-bin');
  const linuxAgentBin = byId('agent-linux-bin');
  const advancedArtifacts = artifacts.filter((a) => ADVANCED_IDS.has(a.id));

  return (
    <div className="space-y-6 max-w-5xl">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="text-base font-semibold">Apps &amp; Installers</h1>
          <p className="text-xs text-[var(--k-text-muted)]">
            Three simple editions — every download is pre-configured for your Kestrel server automatically.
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

      {/* Server Credentials Helper Bar */}
      <div className="p-3 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex items-center gap-2 text-xs text-[var(--k-text-muted)]">
          <KeyRound className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
          <span>
            <strong className="text-[var(--k-text)]">Easy setup:</strong> macOS &amp; Linux commands auto-configure everything. On fresh Windows installs, paste your URL &amp; Token (upgrades pre-fill automatically).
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

      {/* EDITION 1: KESTREL FULL (Console + Host Agent) */}
      <section className="p-4 sm:p-5 rounded-xl bg-[var(--k-surface)] border border-emerald-500/30 space-y-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div className="flex items-start gap-2.5">
            <div className="w-9 h-9 rounded-lg bg-emerald-500/10 border border-emerald-500/25 flex items-center justify-center shrink-0">
              <Sparkles className="w-4 h-4 text-emerald-500" />
            </div>
            <div>
              <div className="flex items-center gap-2">
                <h2 className="text-sm font-semibold">1. Kestrel Full</h2>
                <span className="text-[10px] font-medium px-2 py-0.5 rounded-full bg-emerald-500/10 text-emerald-500 border border-emerald-500/25">
                  Recommended for your own PC / Mac / Linux
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                All-in-one: installs <strong className="text-[var(--k-text)]">Kestrel Console</strong> (to connect out to other machines) + <strong className="text-[var(--k-text)]">24/7 Host Agent</strong> (so you can connect back into this machine, even at the login screen).
              </p>
            </div>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
          {/* Windows Full */}
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <Monitor className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-1">
                  <h3 className="text-sm font-semibold">Windows</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {fullWin?.available ? formatBytes(fullWin.size_bytes) : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Console desktop app + Windows Boot Service (auto-updates included).
                </p>
              </div>
            </div>
            {fullWin?.available ? (
              <button
                type="button"
                onClick={() => void triggerDownload(fullWin.download_url, false)}
                className="w-full py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
              >
                <Download className="w-3.5 h-3.5" />
                Full-Setup.exe
              </button>
            ) : (
              <div className="w-full py-2 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs text-[var(--k-text-subtle)] text-center">
                Build pending
              </div>
            )}
          </div>

          {/* macOS Full */}
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <Laptop className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-1">
                  <h3 className="text-sm font-semibold">macOS</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {macAgentBin?.available ? 'Ready' : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Console.app + Host Agent boot LaunchAgent + signing cert.
                </p>
              </div>
            </div>
            <div className="flex gap-1.5">
              <button
                type="button"
                onClick={() =>
                  void handleCopyTicketScript(
                    'mac-full',
                    'kestrel-install-full-macos.sh',
                    'bash',
                    'macOS Full Terminal command'
                  )
                }
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
              >
                {copiedId === 'mac-full' ? <Check className="w-3.5 h-3.5" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'mac-full' ? 'Copied' : 'Copy Command'}
              </button>
              <button
                type="button"
                onClick={() => void triggerDownload('/api/downloads/kestrel-install-full-macos.sh', true)}
                className="px-2.5 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Download macOS Full .sh script"
              >
                <Download className="w-3.5 h-3.5" />
                .sh
              </button>
            </div>
          </div>

          {/* Linux Full */}
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <Terminal className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-1">
                  <h3 className="text-sm font-semibold">Linux</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {linuxAgentBin?.available ? 'Ready' : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Console desktop app + app menu launcher + systemd boot service.
                </p>
              </div>
            </div>
            <div className="flex gap-1.5">
              <button
                type="button"
                onClick={() =>
                  void handleCopyTicketScript(
                    'linux-full',
                    'kestrel-install-full-linux.sh',
                    'bash',
                    'Linux Full Terminal command'
                  )
                }
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
              >
                {copiedId === 'linux-full' ? <Check className="w-3.5 h-3.5" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'linux-full' ? 'Copied' : 'Copy Command'}
              </button>
              <button
                type="button"
                onClick={() => void triggerDownload('/api/downloads/kestrel-install-full-linux.sh', true)}
                className="px-2.5 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Download Linux Full .sh script"
              >
                <Download className="w-3.5 h-3.5" />
                .sh
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* EDITION 2: KESTREL HOST AGENT (Unattended Service Only) */}
      <section className="p-4 sm:p-5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-4">
        <div className="flex items-start gap-2.5">
          <div className="w-9 h-9 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0">
            <Server className="w-4 h-4 text-[var(--k-text)]" />
          </div>
          <div>
            <h2 className="text-sm font-semibold">2. Kestrel Host Agent Only</h2>
            <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
              Unattended background boot service only — ideal for servers, home PCs, or machines you only connect <strong className="text-[var(--k-text)]">TO</strong>.
            </p>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
          {/* Windows Agent */}
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <Monitor className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-1">
                  <h3 className="text-sm font-semibold">Windows</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {agentWin?.available ? formatBytes(agentWin.size_bytes) : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Boot service + system tray + auto-updates.
                </p>
              </div>
            </div>
            <div className="flex gap-1.5">
              {agentWin?.available ? (
                <button
                  type="button"
                  onClick={() => void triggerDownload(agentWin.download_url, false)}
                  className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
                >
                  <Download className="w-3.5 h-3.5" />
                  Setup.exe
                </button>
              ) : (
                <div className="flex-1 py-2 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs text-[var(--k-text-subtle)] text-center">
                  Pending
                </div>
              )}
              <button
                type="button"
                onClick={() =>
                  void handleCopyTicketScript(
                    'win-ps1',
                    'kestrel-install-windows.ps1',
                    'ps1',
                    'PowerShell install command'
                  )
                }
                className="px-2.5 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Copy Admin PowerShell one-liner"
              >
                {copiedId === 'win-ps1' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
                PS1
              </button>
            </div>
          </div>

          {/* macOS Agent */}
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <Laptop className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-1">
                  <h3 className="text-sm font-semibold">macOS</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {macAgentBin?.available ? formatBytes(macAgentBin.size_bytes) : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Boot LaunchAgent + persistent signing cert.
                </p>
              </div>
            </div>
            <div className="flex gap-1.5">
              <button
                type="button"
                onClick={() =>
                  void handleCopyTicketScript(
                    'mac-agent',
                    'kestrel-install-macos.sh',
                    'bash',
                    'macOS Host Agent Terminal command'
                  )
                }
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
              >
                {copiedId === 'mac-agent' ? <Check className="w-3.5 h-3.5" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'mac-agent' ? 'Copied' : 'Copy Command'}
              </button>
              <button
                type="button"
                onClick={() => void triggerDownload('/api/downloads/kestrel-install-macos.sh', true)}
                className="px-2.5 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Download macOS .sh installer"
              >
                <Download className="w-3.5 h-3.5" />
                .sh
              </button>
            </div>
          </div>

          {/* Linux Agent */}
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <Terminal className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-1">
                  <h3 className="text-sm font-semibold">Linux</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {linuxAgentBin?.available ? formatBytes(linuxAgentBin.size_bytes) : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Desktop or headless systemd boot service.
                </p>
              </div>
            </div>
            <div className="flex gap-1.5">
              <button
                type="button"
                onClick={() =>
                  void handleCopyTicketScript(
                    'linux-agent',
                    'kestrel-install-linux.sh',
                    'bash',
                    'Linux Host Agent Terminal command'
                  )
                }
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
              >
                {copiedId === 'linux-agent' ? <Check className="w-3.5 h-3.5" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'linux-agent' ? 'Copied' : 'Copy Command'}
              </button>
              {agentLinuxDeb?.available && (
                <button
                  type="button"
                  onClick={() => void triggerDownload(agentLinuxDeb.download_url, false)}
                  className="px-2.5 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                  title="Download Debian/Ubuntu .deb package"
                >
                  <Download className="w-3.5 h-3.5" />
                  .deb
                </button>
              )}
            </div>
          </div>
        </div>
      </section>

      {/* EDITION 3: KESTREL QUICK SUPPORT */}
      <section className="p-4 sm:p-5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-4">
        <div className="flex items-start gap-2.5">
          <div className="w-9 h-9 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0">
            <LifeBuoy className="w-4 h-4 text-[var(--k-text)]" />
          </div>
          <div>
            <h2 className="text-sm font-semibold">3. Kestrel Quick Support</h2>
            <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
              Zero-install one-time helper for friends &amp; family — shows a 6-digit code, live permission toggles, and a red Panic Disconnect button.
            </p>
          </div>
        </div>

        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-between gap-3">
            <div className="flex items-start gap-2.5">
              <LifeBuoy className="w-4 h-4 text-[var(--k-text)] mt-0.5 shrink-0" />
              <div className="min-w-0 flex-1">
                <div className="flex items-center justify-between gap-2">
                  <h3 className="text-sm font-semibold">Quick Support (Windows .exe)</h3>
                  <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                    {quickSupportWin?.available ? formatBytes(quickSupportWin.size_bytes) : 'Pending'}
                  </span>
                </div>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Single portable file — nothing installed, leaves no background service.
                </p>
              </div>
            </div>
            {quickSupportWin?.available ? (
              <button
                type="button"
                onClick={() => void triggerDownload(quickSupportWin.download_url, false)}
                className="w-full py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
              >
                <Download className="w-3.5 h-3.5" />
                Download kestrel-quicksupport.exe
              </button>
            ) : (
              <div className="w-full py-2 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs text-[var(--k-text-subtle)] text-center">
                Not available yet
              </div>
            )}
          </div>

          <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex flex-col justify-center gap-1.5">
            <div className="text-xs font-semibold text-[var(--k-text)]">Tip: Send a 1-Click Help Link</div>
            <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">
              Open <strong className="text-[var(--k-text)]">Dashboard → Quick Support Links</strong> to generate a temporary link for someone. When they open it, they get a pre-connected download with no setup steps.
            </p>
          </div>
        </div>
      </section>

      {/* COLLAPSIBLE ADVANCED: Standalone / Mobile / Portable / Uploads */}
      <section className="pt-1 border-t border-[var(--k-border)]">
        <button
          onClick={() => setShowAdvanced((v) => !v)}
          className="inline-flex items-center gap-1.5 text-xs font-medium text-[var(--k-text-muted)] hover:text-[var(--k-text)] transition pt-3"
        >
          {showAdvanced ? <ChevronDown className="w-4 h-4" /> : <ChevronRight className="w-4 h-4" />}
          Advanced: Console-Only, Android App, Portable Binaries &amp; Custom Uploads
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
              <button
                type="button"
                onClick={() => doCopy('unix', unixCmd, 'CLI command')}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium"
              >
                {copiedId === 'unix' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
                Copy Raw Agent CLI
              </button>
            </div>

            <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
              {advancedArtifacts.map((a) => {
                const ui = ADVANCED_LABELS[a.id];
                const Icon = ui?.icon ?? Package;
                return (
                  <div
                    key={a.id}
                    className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-col justify-between gap-3"
                  >
                    <div className="flex items-start gap-3">
                      <div className="w-8 h-8 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center shrink-0">
                        <Icon className="w-4 h-4 text-[var(--k-text)]" />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-2">
                          <h3 className="text-xs font-semibold truncate">{ui?.title ?? a.label}</h3>
                          <span className="text-[11px] font-mono text-[var(--k-text-subtle)] shrink-0">
                            {a.available ? formatBytes(a.size_bytes) : 'Pending'}
                          </span>
                        </div>
                        <p className="text-[11px] text-[var(--k-text-muted)] mt-0.5 leading-snug">
                          {ui?.subtitle ?? a.description}
                        </p>
                      </div>
                    </div>
                    <div className="flex gap-1.5">
                      {a.available ? (
                        <button
                          type="button"
                          onClick={() =>
                            void triggerDownload(a.download_url, a.id === 'agent-win-portable')
                          }
                          className="flex-1 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] font-medium text-xs flex items-center justify-center gap-1.5 transition"
                        >
                          <Download className="w-3.5 h-3.5" />
                          Download
                        </button>
                      ) : (
                        <div className="flex-1 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs text-[var(--k-text-subtle)] text-center">
                          Not available yet
                        </div>
                      )}
                      <label
                        className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 cursor-pointer shrink-0"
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
                    </div>
                  </div>
                );
              })}
            </div>
          </div>
        )}
      </section>
    </div>
  );
};
