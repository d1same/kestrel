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
} from 'lucide-react';
import { api, getAuthToken } from '../lib/api';
import { buildAgentWsUrl, buildPublicBaseUrl, copyText, formatBytes } from '../lib/clipboard';
import { DownloadArtifact } from '../lib/types';

interface DownloadsPanelProps {
  publicUrl?: string | null;
  enrollToken: string | null;
  onToast: (msg: string) => void;
}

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
    onToast(`Uploaded ${okCount}/${matched.length} installers to /bins`);
    load();
  };

  const handleSyncBundled = async () => {
    setSyncing(true);
    try {
      const r = await api.syncBundledDownloads(true);
      if (r.bundled_available === 0) {
        onToast('No bundled installers in container image (dev mode)');
      } else {
        onToast(
          `Synced ${r.bundled_available} bundled installers (${r.installed} installed, ${r.updated} updated, ${r.up_to_date} current)`
        );
      }
      load();
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Sync failed');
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
      onToast(`Uploaded ${filename} cleanly to /bins`);
      load();
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Upload failed');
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

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div>
          <h1 className="text-base font-semibold">Apps & Host Agent Downloads</h1>
          <p className="text-xs text-[var(--k-text-muted)]">
            Install native Windows & Android controllers, unattended host agents, or Friends & Family Quick Support.
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <label className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium cursor-pointer">
            <Upload className="w-3.5 h-3.5" />
            {uploading ? `Uploading ${uploading}...` : 'Bulk Upload'}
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
            title="Sync or restore all official installers bundled inside this server version"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${syncing ? 'animate-spin' : ''}`} />
            Sync Bundled
          </button>
          <button
            onClick={load}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
            Rescan /bins
          </button>
        </div>
      </div>

      {/* Quick Install Highlights: Windows + Android */}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center gap-2">
            <Monitor className="w-4 h-4 text-[var(--k-text-muted)]" />
            <h2 className="text-sm font-semibold">Windows 1-Click Unattended Agent Setup</h2>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Downloads <code className="text-[var(--k-text)]">kestrel-agent.exe</code>, registers a startup task for unattended access, and connects outbound over port 443.
          </p>
          <div className="flex flex-wrap gap-2">
            <a
              href={winInstallUrl}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs inline-flex items-center gap-1.5"
            >
              <Download className="w-3.5 h-3.5" />
              Download .ps1 Installer
            </a>
            <button
              onClick={() => doCopy('win1', winOneLiner, 'PowerShell installer command')}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              {copiedId === 'win1' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              Copy PowerShell One-Liner
            </button>
          </div>
        </div>

        <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
          <div className="flex items-center gap-2">
            <Smartphone className="w-4 h-4 text-[var(--k-text-muted)]" />
            <h2 className="text-sm font-semibold">Android App (PWA or Standalone APK)</h2>
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Open <span className="font-mono text-[var(--k-text)]">{baseUrl}</span> in Android Chrome → <strong>Install app</strong> for instant full-screen PWA (Virtual Trackpad + Quick Keys + QR Approver), or download the standalone <code className="text-[var(--k-text)]">.apk</code> below once placed in <code className="text-[var(--k-text)]">/bins</code>.
          </p>
          <div className="flex items-center gap-2 text-[11px] text-emerald-500">
            <ShieldCheck className="w-3.5 h-3.5" />
            <span>Zero Google Play tracking • Connects directly over Pangolin or Tailscale/WireGuard VPN</span>
          </div>
        </div>
      </div>

      {/* Binary Artifact Catalog from /bins */}
      <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3.5">
        {artifacts.map((a) => (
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
                  {a.available && a.source === 'bundled' && (
                    <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-emerald-500/10 text-emerald-500 border border-emerald-500/20">
                      Auto-Synced
                    </span>
                  )}
                  {a.available && a.source === 'custom' && (
                    <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-amber-500/10 text-amber-500 border border-amber-500/20">
                      {a.bundled_update_available ? 'Custom (Update Ready)' : 'Custom'}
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
              {a.sha256 && (
                <div
                  className="font-mono text-[10px] text-[var(--k-text-subtle)] truncate pt-1"
                  title={`SHA-256: ${a.sha256}`}
                >
                  SHA256: {a.sha256.slice(0, 20)}...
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
                  Not uploaded
                </div>
              )}
              <label
                className="px-3 py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1 cursor-pointer shrink-0"
                title={`Upload ${a.filename} to server /bins`}
              >
                <Upload className="w-3.5 h-3.5" />
                {uploading === a.filename ? '...' : a.available ? 'Replace' : 'Upload'}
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
        ))}
      </div>

      {/* macOS / Linux 1-Click Auto-Start Installers */}
      <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-semibold flex items-center gap-1.5">
            <Terminal className="w-3.5 h-3.5 text-[var(--k-text-muted)]" />
            macOS (LaunchAgent) & Linux (systemd) 1-Click Installers
          </span>
          <div className="flex items-center gap-2">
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
            <button
              onClick={() => doCopy('unix', unixCmd, 'Enrollment command')}
              className="text-xs text-[var(--k-text-muted)] hover:text-[var(--k-text)] inline-flex items-center gap-1"
            >
              {copiedId === 'unix' ? <Check className="w-3.5 h-3.5 text-emerald-500" /> : <Copy className="w-3.5 h-3.5" />}
              Copy CLI
            </button>
          </div>
        </div>
        <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] break-all">
          {unixCmd}
        </div>
      </div>
    </div>
  );
};
