import React, { useState } from 'react';
import {
  Cpu,
  HardDrive,
  Network,
  Copy,
  Check,
  RefreshCw,
  XCircle,
  Activity,
} from 'lucide-react';
import { copyText } from '../lib/clipboard';
import { FullDiagnosticsReport } from '../lib/types';
import { DeviceHealthPanels } from './rmm/DeviceHealthPanels';

interface DeviceDiagnosticsTabProps {
  deviceId?: string;
  report: FullDiagnosticsReport | null;
  loading: boolean;
  latencyHistory: number[];
  actionFeedback: string | null;
  onRefresh: () => void;
  onKillProcess: (pid: number, name: string) => void;
}

function formatUptime(secs: number): string {
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m`;
  return `${m}m`;
}

export const DeviceDiagnosticsTab: React.FC<DeviceDiagnosticsTabProps> = ({
  deviceId,
  report,
  loading,
  latencyHistory,
  actionFeedback,
  onRefresh,
  onKillProcess,
}) => {
  const [copiedSerial, setCopiedSerial] = useState(false);
  const [copiedReport, setCopiedReport] = useState(false);
  const [procFilter, setProcFilter] = useState('');

  const handleCopyReport = async () => {
    if (!report) return;
    const md = [
      `# Kestrel Device Support Report — ${report.hostname}`,
      `- **Manufacturer / Model:** ${report.hardware.manufacturer} ${report.hardware.model}`,
      `- **Serial Number:** ${report.hardware.serial_number}`,
      `- **BIOS:** ${report.hardware.bios_version}`,
      `- **OS:** ${report.os_version} (${report.arch}, kernel ${report.kernel_version})`,
      `- **Uptime:** ${formatUptime(report.uptime_secs)}`,
      `- **CPU:** ${report.cpu_brand} (${report.physical_cores}C/${report.logical_cores}T @ ${report.cpu_freq_mhz} MHz, ${report.cpu_usage_percent}%)`,
      `- **GPU:** ${report.hardware.gpus.join(', ') || 'Unknown'}${report.hardware.hw_encoder ? ` [HW: ${report.hardware.hw_encoder}]` : ''}`,
      `- **RAM:** ${(report.ram_used_mb / 1024).toFixed(1)} / ${(report.ram_total_mb / 1024).toFixed(1)} GB`,
      `- **Disks:**`,
      ...report.disks.map(
        (d) => `  - ${d.mount_point} (${d.file_system}): ${d.used_gb} / ${d.total_gb} GB`
      ),
      `- **Network:**`,
      ...report.networks
        .filter((n) => n.ips.length > 0)
        .map((n) => `  - ${n.name} (${n.mac}): ${n.ips.join(', ')}`),
    ].join('\n');

    if (await copyText(md)) {
      setCopiedReport(true);
      setTimeout(() => setCopiedReport(false), 2000);
    }
  };

  // Build tiny zero-allocation latency sparkline SVG path
  const sparkPoints = (() => {
    if (latencyHistory.length < 2) return '';
    const maxVal = Math.max(40, ...latencyHistory);
    return latencyHistory
      .map((v, i) => {
        const x = (i / (latencyHistory.length - 1)) * 100;
        const y = 24 - (Math.min(v, maxVal) / maxVal) * 20;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(' ');
  })();

  if (!report) {
    return (
      <div className="py-10 text-center space-y-3">
        <Cpu className="w-6 h-6 text-[var(--k-text-subtle)] mx-auto animate-pulse" />
        <div className="text-xs text-[var(--k-text-muted)]">
          {loading ? 'Collecting hardware inventory, serial & disks…' : 'Hardware report not loaded yet'}
        </div>
        <button
          onClick={onRefresh}
          className="px-3 py-1.5 rounded-md k-btn-primary text-xs font-medium"
        >
          Load Diagnostics
        </button>
      </div>
    );
  }

  const ramPct =
    report.ram_total_mb > 0 ? Math.round((report.ram_used_mb / report.ram_total_mb) * 100) : 0;
  const visibleProcs = report.processes.filter((p) =>
    procFilter.trim() ? p.name.toLowerCase().includes(procFilter.toLowerCase()) : true
  );

  return (
    <div className="space-y-3 text-xs">
      <div className="flex items-center justify-between gap-1.5">
        <button
          onClick={handleCopyReport}
          className="flex-1 py-1.5 px-2.5 rounded-md k-btn-primary font-medium text-[11px] flex items-center justify-center gap-1.5"
        >
          {copiedReport ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
          {copiedReport ? 'Copied Report' : 'Copy Support Report'}
        </button>
        <button
          onClick={onRefresh}
          title="Refresh Hardware & Processes"
          className="p-1.5 rounded-md k-btn-secondary"
        >
          <RefreshCw className={`w-3.5 h-3.5 ${loading ? 'animate-spin' : ''}`} />
        </button>
      </div>

      {actionFeedback && (
        <div className="p-2 rounded-md bg-emerald-500/10 border border-emerald-500/25 text-[11px] text-emerald-400">
          {actionFeedback}
        </div>
      )}

      {/* Latency Sparkline */}
      {latencyHistory.length > 1 && (
        <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-1">
          <div className="flex items-center justify-between text-[10px] text-[var(--k-text-muted)] font-mono tabular-nums">
            <span className="flex items-center gap-1 uppercase tracking-wider">
              <Activity className="w-3 h-3 text-emerald-400" />
              Link Latency
            </span>
            <span className="text-[var(--k-text)]">{latencyHistory[latencyHistory.length - 1]} ms</span>
          </div>
          <svg viewBox="0 0 100 26" className="w-full h-6 overflow-visible">
            <polyline
              fill="none"
              stroke="#10b981"
              strokeWidth="1.5"
              points={sparkPoints}
            />
          </svg>
        </div>
      )}

      {/* System Identity & Serial Number */}
      <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-1.5">
        <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium">
          Hardware &amp; Serial
        </div>
        <div className="space-y-1 text-[11px]">
          <div className="flex justify-between gap-2">
            <span className="text-[var(--k-text-subtle)]">Model</span>
            <span className="text-[var(--k-text)] text-right truncate">
              {report.hardware.manufacturer} {report.hardware.model}
            </span>
          </div>
          <div className="flex justify-between items-center gap-2">
            <span className="text-[var(--k-text-subtle)]">Serial</span>
            <button
              onClick={async () => {
                if (await copyText(report.hardware.serial_number)) {
                  setCopiedSerial(true);
                  setTimeout(() => setCopiedSerial(false), 1800);
                }
              }}
              className="font-mono text-emerald-400 hover:text-emerald-300 inline-flex items-center gap-1 truncate"
              title="Click to copy serial number"
            >
              <span className="truncate max-w-[155px]">{report.hardware.serial_number}</span>
              {copiedSerial ? <Check className="w-3 h-3 shrink-0" /> : <Copy className="w-3 h-3 shrink-0" />}
            </button>
          </div>
          <div className="flex justify-between gap-2">
            <span className="text-[var(--k-text-subtle)]">BIOS</span>
            <span className="font-mono text-[var(--k-text-muted)] truncate">{report.hardware.bios_version}</span>
          </div>
          <div className="flex justify-between gap-2">
            <span className="text-[var(--k-text-subtle)]">OS</span>
            <span className="text-[var(--k-text)] text-right truncate">{report.os_version}</span>
          </div>
          <div className="flex justify-between gap-2">
            <span className="text-[var(--k-text-subtle)]">Uptime</span>
            <span className="font-mono text-[var(--k-text-muted)] tabular-nums">{formatUptime(report.uptime_secs)}</span>
          </div>
        </div>
      </div>

      {/* CPU, GPU & RAM */}
      <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-2">
        <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium flex items-center gap-1.5">
          <Cpu className="w-3 h-3" />
          Compute &amp; Memory
        </div>
        <div className="text-[11px] text-[var(--k-text)] font-medium leading-snug">{report.cpu_brand}</div>
        <div className="flex justify-between font-mono text-[10px] text-[var(--k-text-muted)] tabular-nums">
          <span>
            {report.physical_cores}C / {report.logical_cores}T · {report.cpu_freq_mhz} MHz
          </span>
          <span className="text-[var(--k-text)]">{report.cpu_usage_percent.toFixed(0)}%</span>
        </div>

        <div className="space-y-1">
          <div className="flex justify-between font-mono text-[10px] text-[var(--k-text-muted)] tabular-nums">
            <span>RAM</span>
            <span className="text-[var(--k-text)]">
              {(report.ram_used_mb / 1024).toFixed(1)} / {(report.ram_total_mb / 1024).toFixed(1)} GB ({ramPct}%)
            </span>
          </div>
          <div className="w-full h-1.5 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
            <div className="h-full bg-emerald-500 rounded-full" style={{ width: `${ramPct}%` }} />
          </div>
        </div>

        {report.hardware.gpus.length > 0 && (
          <div className="pt-1.5 border-t border-[var(--k-border-subtle)] space-y-0.5">
            <div className="text-[10px] text-[var(--k-text-subtle)]">GPU &amp; HW Codec</div>
            {report.hardware.gpus.map((g, i) => (
              <div key={i} className="text-[11px] text-[var(--k-text-muted)] truncate" title={g}>
                {g}
              </div>
            ))}
            {report.hardware.hw_encoder && (
              <span className="inline-block text-[10px] font-mono px-1.5 py-0.5 rounded bg-emerald-500/12 text-emerald-400 border border-emerald-500/20">
                {report.hardware.hw_encoder}
              </span>
            )}
          </div>
        )}
      </div>

      {/* Storage Drives */}
      {report.disks.length > 0 && (
        <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-2">
          <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium flex items-center gap-1.5">
            <HardDrive className="w-3 h-3" />
            Storage ({report.disks.length})
          </div>
          {report.disks.map((d, idx) => {
            const pct = d.total_gb > 0 ? Math.min(100, Math.round((d.used_gb / d.total_gb) * 100)) : 0;
            return (
              <div key={idx} className="space-y-1">
                <div className="flex justify-between font-mono text-[10px] tabular-nums">
                  <span className="text-[var(--k-text)] truncate">
                    {d.mount_point} <span className="text-[var(--k-text-subtle)]">({d.file_system})</span>
                  </span>
                  <span className="text-[var(--k-text-muted)] shrink-0">
                    {d.used_gb}/{d.total_gb} GB
                  </span>
                </div>
                <div className="w-full h-1 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
                  <div
                    className={`h-full rounded-full ${pct > 88 ? 'bg-red-500' : 'bg-[var(--k-text-muted)]'}`}
                    style={{ width: `${pct}%` }}
                  />
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Network Interfaces */}
      {report.networks.some((n) => n.ips.length > 0) && (
        <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-1.5">
          <div className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium flex items-center gap-1.5">
            <Network className="w-3 h-3" />
            Network Interfaces
          </div>
          <div className="space-y-1.5 max-h-28 overflow-y-auto">
            {report.networks
              .filter((n) => n.ips.length > 0)
              .map((n, idx) => (
                <div key={idx} className="text-[10px] font-mono">
                  <div className="flex justify-between text-[var(--k-text)]">
                    <span className="truncate">{n.name}</span>
                    <span className="text-[var(--k-text-subtle)]">{n.mac}</span>
                  </div>
                  <div className="text-[var(--k-text-muted)] truncate">{n.ips.join(', ')}</div>
                </div>
              ))}
          </div>
        </div>
      )}

      {/* Live Task Manager with End Task */}
      <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-2">
        <div className="flex items-center justify-between gap-2">
          <span className="text-[10px] uppercase tracking-[0.08em] text-[var(--k-text-subtle)] font-medium">
            Top Processes
          </span>
          <input
            value={procFilter}
            onChange={(e) => setProcFilter(e.target.value)}
            placeholder="Filter…"
            className="w-24 px-1.5 py-0.5 rounded k-input text-[10px]"
          />
        </div>
        <div className="space-y-1 max-h-48 overflow-y-auto font-mono text-[10px] tabular-nums">
          {visibleProcs.map((p) => (
            <div
              key={p.pid}
              className="flex items-center justify-between gap-1.5 px-1.5 py-1 rounded bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] transition-colors"
            >
              <span className="truncate text-[var(--k-text)]" title={`${p.name} (PID ${p.pid})`}>
                {p.name}
              </span>
              <div className="flex items-center gap-1.5 shrink-0">
                <span className="text-[var(--k-text-muted)]">{p.memory_mb} MB</span>
                <button
                  onClick={() => onKillProcess(p.pid, p.name)}
                  title={`End ${p.name} (PID ${p.pid})`}
                  className="text-[var(--k-text-subtle)] hover:text-red-400 transition-colors"
                >
                  <XCircle className="w-3 h-3" />
                </button>
              </div>
            </div>
          ))}
        </div>
      </div>

      {deviceId && <DeviceHealthPanels deviceId={deviceId} />}
    </div>
  );
};
