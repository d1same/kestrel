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
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-[17px] font-semibold tracking-tight">Installers</h1>
          <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
            Pre-configured downloads for Windows, macOS, and Linux.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            onClick={() => doCopy('srv-url', baseUrl, 'Server URL')}
            className="px-2.5 py-1.5 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1.5"
          >
            {copiedId === 'srv-url' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
            Server URL
          </button>
          <button
            onClick={() => doCopy('enr-tok', enrollToken || '', 'Enrollment Token')}
            disabled={!enrollToken}
            className="px-2.5 py-1.5 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1.5 disabled:opacity-50"
          >
            {copiedId === 'enr-tok' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
            Enroll Token
          </button>
          <button
            onClick={load}
            aria-label="Refresh installers"
            title="Refresh installers"
            className="p-1.5 rounded-md k-btn-ghost"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
          </button>
        </div>
      </div>

      {/* EDITION 1: KESTREL FULL (Console + Host Agent) */}
      <section className="space-y-2.5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <div className="flex items-baseline gap-2.5">
            <h2 className="text-sm font-semibold">Kestrel Full</h2>
            <span className="text-[11px] font-medium text-[var(--k-accent)]">Recommended</span>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Desktop Console + 24/7 Host Agent boot service
          </p>
        </div>

        <div className="rounded-lg k-panel grid grid-cols-1 md:grid-cols-3 divide-y md:divide-y-0 md:divide-x divide-[var(--k-border-subtle)] overflow-hidden">
          {/* Windows Full */}
          <div className="p-4 flex flex-col justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Monitor className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                  <h3 className="text-[13px] font-semibold">Windows</h3>
                </div>
                <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums">
                  {fullWin?.available ? formatBytes(fullWin.size_bytes) : 'Pending'}
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)]">
                Console app + Windows Boot Service with auto-updates.
              </p>
            </div>
            {fullWin?.available ? (
              <button
                type="button"
                onClick={() => void triggerDownload(fullWin.download_url, false)}
                className="w-full py-2 rounded-md k-btn-primary font-medium text-xs flex items-center justify-center gap-1.5"
              >
                <Download className="w-3.5 h-3.5" />
                Full-Setup.exe
              </button>
            ) : (
              <div className="w-full py-2 rounded-md bg-[var(--k-surface-2)] text-xs text-[var(--k-text-subtle)] text-center">
                Build pending
              </div>
            )}
          </div>

          {/* macOS Full */}
          <div className="p-4 flex flex-col justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Laptop className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                  <h3 className="text-[13px] font-semibold">macOS</h3>
                </div>
                <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                  {macAgentBin?.available ? 'Ready' : 'Pending'}
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)]">
                Console.app + LaunchAgent boot service + signing cert.
              </p>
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
                className="flex-1 py-2 rounded-md k-btn-primary font-medium text-xs flex items-center justify-center gap-1.5"
              >
                {copiedId === 'mac-full' ? <Check className="w-3.5 h-3.5" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'mac-full' ? 'Copied' : 'Copy Command'}
              </button>
              <button
                type="button"
                onClick={() => void triggerDownload('/api/downloads/kestrel-install-full-macos.sh', true)}
                className="px-2.5 py-2 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Download macOS Full .sh script"
              >
                <Download className="w-3.5 h-3.5" />
                .sh
              </button>
            </div>
          </div>

          {/* Linux Full */}
          <div className="p-4 flex flex-col justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Terminal className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                  <h3 className="text-[13px] font-semibold">Linux</h3>
                </div>
                <span className="text-[11px] font-mono text-[var(--k-text-subtle)]">
                  {linuxAgentBin?.available ? 'Ready' : 'Pending'}
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)]">
                Console desktop app + launcher + systemd boot service.
              </p>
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
                className="flex-1 py-2 rounded-md k-btn-primary font-medium text-xs flex items-center justify-center gap-1.5"
              >
                {copiedId === 'linux-full' ? <Check className="w-3.5 h-3.5" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'linux-full' ? 'Copied' : 'Copy Command'}
              </button>
              <button
                type="button"
                onClick={() => void triggerDownload('/api/downloads/kestrel-install-full-linux.sh', true)}
                className="px-2.5 py-2 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Download Linux Full .sh script"
              >
                <Download className="w-3.5 h-3.5" />
                .sh
              </button>
            </div>
          </div>
        </div>
      </section>

      {/* EDITION 2: HOST AGENT ONLY */}
      <section className="space-y-2.5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <div className="flex items-center gap-2">
            <Server className="w-3.5 h-3.5 text-[var(--k-text-subtle)]" />
            <h2 className="text-sm font-semibold">Host Agent Only</h2>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Unattended background service for servers &amp; headless targets
          </p>
        </div>

        <div className="rounded-lg k-panel grid grid-cols-1 md:grid-cols-3 divide-y md:divide-y-0 md:divide-x divide-[var(--k-border-subtle)] overflow-hidden">
          {/* Windows Agent */}
          <div className="p-4 flex flex-col justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Monitor className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                  <h3 className="text-[13px] font-semibold">Windows</h3>
                </div>
                <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums">
                  {agentWin?.available ? formatBytes(agentWin.size_bytes) : 'Pending'}
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)]">
                Boot service + system tray + auto-updates.
              </p>
            </div>
            <div className="flex gap-1.5">
              {agentWin?.available ? (
                <button
                  type="button"
                  onClick={() => void triggerDownload(agentWin.download_url, false)}
                  className="flex-1 py-2 rounded-md k-btn-secondary font-medium text-xs flex items-center justify-center gap-1.5"
                >
                  <Download className="w-3.5 h-3.5" />
                  Setup.exe
                </button>
              ) : (
                <div className="flex-1 py-2 rounded-md bg-[var(--k-surface-2)] text-xs text-[var(--k-text-subtle)] text-center">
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
                className="px-2.5 py-2 rounded-md k-btn-ghost border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Copy Admin PowerShell one-liner"
              >
                {copiedId === 'win-ps1' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
                PS1
              </button>
            </div>
          </div>

          {/* macOS Agent */}
          <div className="p-4 flex flex-col justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Laptop className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                  <h3 className="text-[13px] font-semibold">macOS</h3>
                </div>
                <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums">
                  {macAgentBin?.available ? formatBytes(macAgentBin.size_bytes) : 'Pending'}
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)]">
                Boot LaunchAgent + persistent signing cert.
              </p>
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
                className="flex-1 py-2 rounded-md k-btn-secondary font-medium text-xs flex items-center justify-center gap-1.5"
              >
                {copiedId === 'mac-agent' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'mac-agent' ? 'Copied' : 'Copy Command'}
              </button>
              <button
                type="button"
                onClick={() => void triggerDownload('/api/downloads/kestrel-install-macos.sh', true)}
                className="px-2.5 py-2 rounded-md k-btn-ghost border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
                title="Download macOS .sh installer"
              >
                <Download className="w-3.5 h-3.5" />
                .sh
              </button>
            </div>
          </div>

          {/* Linux Agent */}
          <div className="p-4 flex flex-col justify-between gap-4">
            <div className="space-y-1">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Terminal className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                  <h3 className="text-[13px] font-semibold">Linux</h3>
                </div>
                <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums">
                  {linuxAgentBin?.available ? formatBytes(linuxAgentBin.size_bytes) : 'Pending'}
                </span>
              </div>
              <p className="text-xs text-[var(--k-text-muted)]">
                Desktop or headless systemd boot service.
              </p>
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
                className="flex-1 py-2 rounded-md k-btn-secondary font-medium text-xs flex items-center justify-center gap-1.5"
              >
                {copiedId === 'linux-agent' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Terminal className="w-3.5 h-3.5" />}
                {copiedId === 'linux-agent' ? 'Copied' : 'Copy Command'}
              </button>
              {agentLinuxDeb?.available && (
                <button
                  type="button"
                  onClick={() => void triggerDownload(agentLinuxDeb.download_url, false)}
                  className="px-2.5 py-2 rounded-md k-btn-ghost border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 shrink-0"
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

      {/* EDITION 3: QUICK SUPPORT */}
      <section className="space-y-2.5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <div className="flex items-center gap-2">
            <LifeBuoy className="w-3.5 h-3.5 text-[var(--k-text-subtle)]" />
            <h2 className="text-sm font-semibold">Quick Support</h2>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Zero-install one-time helper with 6-digit code &amp; live disconnect
          </p>
        </div>

        <div className="rounded-lg k-panel p-4 flex flex-wrap items-center justify-between gap-4">
          <div className="space-y-0.5 min-w-0">
            <div className="flex items-center gap-2">
              <span className="text-[13px] font-semibold">kestrel-quicksupport.exe</span>
              <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums">
                {quickSupportWin?.available ? formatBytes(quickSupportWin.size_bytes) : 'Pending'}
              </span>
            </div>
            <p className="text-xs text-[var(--k-text-muted)]">
              Portable single executable — leaves nothing behind. Or click <strong>Support Link</strong> in the header for a 1-click invite.
            </p>
          </div>
          {quickSupportWin?.available ? (
            <button
              type="button"
              onClick={() => void triggerDownload(quickSupportWin.download_url, false)}
              className="px-3.5 py-2 rounded-md k-btn-secondary font-medium text-xs inline-flex items-center gap-1.5 shrink-0"
            >
              <Download className="w-3.5 h-3.5" />
              Download .exe
            </button>
          ) : (
            <span className="text-xs text-[var(--k-text-subtle)]">Not available yet</span>
          )}
        </div>
      </section>

      {/* COLLAPSIBLE ADVANCED: Standalone / Mobile / Portable / Uploads */}
      <section className="pt-2 border-t border-[var(--k-border)]">
        <button
          onClick={() => setShowAdvanced((v) => !v)}
          className="inline-flex items-center gap-1.5 text-xs font-medium text-[var(--k-text-muted)] hover:text-[var(--k-text)] transition py-1"
        >
          {showAdvanced ? <ChevronDown className="w-4 h-4" /> : <ChevronRight className="w-4 h-4" />}
          Advanced: Console-Only, Android APK, Portable Binaries &amp; Custom Uploads
        </button>

        {showAdvanced && (
          <div className="space-y-3 mt-3">
            <div className="flex flex-wrap items-center gap-2">
              <label className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md k-btn-secondary text-xs font-medium cursor-pointer">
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
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md k-btn-secondary text-xs font-medium disabled:opacity-50"
              >
                <RefreshCw className={`w-3.5 h-3.5 ${syncing ? 'animate-spin' : ''}`} />
                Sync bundled installers
              </button>
              <button
                type="button"
                onClick={() => doCopy('unix', unixCmd, 'CLI command')}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md k-btn-secondary text-xs font-medium"
              >
                {copiedId === 'unix' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
                Copy Raw Agent CLI
              </button>
            </div>

            <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] overflow-hidden">
              {advancedArtifacts.map((a) => {
                const ui = ADVANCED_LABELS[a.id];
                const Icon = ui?.icon ?? Package;
                return (
                  <div
                    key={a.id}
                    className="px-4 py-3 flex flex-wrap items-center justify-between gap-3 hover:bg-[var(--k-surface-2)]/35 transition-colors"
                  >
                    <div className="flex items-center gap-3 min-w-0 flex-1">
                      <Icon className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <span className="text-xs font-medium truncate">{ui?.title ?? a.label}</span>
                          <span className="text-[11px] font-mono text-[var(--k-text-subtle)] tabular-nums shrink-0">
                            {a.available ? formatBytes(a.size_bytes) : 'Pending'}
                          </span>
                        </div>
                        <div className="text-[11px] text-[var(--k-text-muted)] truncate">
                          {ui?.subtitle ?? a.description}
                        </div>
                      </div>
                    </div>
                    <div className="flex items-center gap-1.5 shrink-0">
                      {a.available ? (
                        <button
                          type="button"
                          onClick={() =>
                            void triggerDownload(a.download_url, a.id === 'agent-win-portable')
                          }
                          className="px-2.5 py-1.5 rounded-md k-btn-secondary font-medium text-xs inline-flex items-center gap-1"
                        >
                          <Download className="w-3.5 h-3.5" />
                          Download
                        </button>
                      ) : (
                        <span className="text-[11px] text-[var(--k-text-subtle)] px-2">Pending</span>
                      )}
                      <label
                        className="px-2.5 py-1.5 rounded-md k-btn-ghost border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 cursor-pointer"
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
