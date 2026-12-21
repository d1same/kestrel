import React, { useEffect, useState } from 'react';
import {
  Activity,
  FileWarning,
  HardDrive,
  Loader2,
  Lock,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
} from 'lucide-react';
import { api } from '../../lib/api';
import { DeviceMetricsResponse, DiskHealthReport, EventLogsReport } from '../../lib/types';

interface DeviceHealthPanelsProps {
  deviceId: string;
}

function Sparkline({
  values,
  color,
  label,
  unit = '%',
}: {
  values: number[];
  color: string;
  label: string;
  unit?: string;
}) {
  const latest = values.length > 0 ? values[values.length - 1] : 0;
  const max = Math.max(100, ...values);
  const w = 220;
  const h = 46;
  const pts =
    values.length > 1
      ? values
          .map((v, i) => {
            const x = (i / (values.length - 1)) * w;
            const y = h - (Math.min(v, max) / max) * (h - 6) - 3;
            return `${x.toFixed(1)},${y.toFixed(1)}`;
          })
          .join(' ')
      : `0,${h - 3} ${w},${h - 3}`;

  return (
    <div className="rounded-md border border-[var(--k-border)] bg-[var(--k-bg)] p-2.5">
      <div className="flex items-center justify-between text-[11px] mb-1">
        <span className="text-[var(--k-text-muted)]">{label}</span>
        <span className="font-mono text-[var(--k-text)] tabular-nums">
          {latest.toFixed(1)}
          {unit}
        </span>
      </div>
      <svg viewBox={`0 0 ${w} ${h}`} className="w-full h-11 overflow-visible">
        <polyline
          fill="none"
          stroke={color}
          strokeWidth="1.75"
          strokeLinejoin="round"
          strokeLinecap="round"
          points={pts}
        />
      </svg>
    </div>
  );
}

export const DeviceHealthPanels: React.FC<DeviceHealthPanelsProps> = ({ deviceId }) => {
  const [hours, setHours] = useState<24 | 168 | 720>(24);
  const [metrics, setMetrics] = useState<DeviceMetricsResponse | null>(null);
  const [metricsLoading, setMetricsLoading] = useState(false);

  const [eventLevel, setEventLevel] = useState<'error' | 'warning' | 'all'>('error');
  const [eventLogs, setEventLogs] = useState<EventLogsReport | null>(null);
  const [logsLoading, setLogsLoading] = useState(false);

  const [diskHealth, setDiskHealth] = useState<DiskHealthReport | null>(null);
  const [diskLoading, setDiskLoading] = useState(false);

  const loadMetrics = async (h = hours) => {
    setMetricsLoading(true);
    try {
      setMetrics(await api.getDeviceMetrics(deviceId, h));
    } catch {
      // ignore if offline/empty
    } finally {
      setMetricsLoading(false);
    }
  };

  const loadEventLogs = async (lvl = eventLevel) => {
    setLogsLoading(true);
    try {
      setEventLogs(await api.getDeviceEventLogs(deviceId, lvl, 60));
    } catch {
      setEventLogs(null);
    } finally {
      setLogsLoading(false);
    }
  };

  const loadDiskHealth = async () => {
    setDiskLoading(true);
    try {
      setDiskHealth(await api.getDeviceDiskHealth(deviceId));
    } catch {
      setDiskHealth(null);
    } finally {
      setDiskLoading(false);
    }
  };

  useEffect(() => {
    loadMetrics(hours);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [deviceId, hours]);

  const cpuVals = (metrics?.points || []).map((p) => p.cpu_percent);
  const ramVals = (metrics?.points || []).map((p) => p.ram_percent);
  const diskVals = (metrics?.points || []).map((p) => p.disk_percent);

  return (
    <div className="space-y-3 mt-3">
      {/* Telemetry History (24h / 7d / 30d) */}
      <div className="rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] p-3 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            <Activity className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            <span className="text-[10px] font-medium text-[var(--k-text-subtle)] uppercase tracking-[0.08em]">
              Telemetry History
            </span>
            {metrics && (
              <span className="text-[10px] px-1.5 py-0.5 rounded bg-emerald-500/12 text-emerald-400 font-mono tabular-nums">
                {metrics.uptime_percent.toFixed(1)}% · {metrics.points.length} pts
              </span>
            )}
          </div>
          <div className="flex items-center gap-1">
            {([24, 168, 720] as const).map((h) => (
              <button
                key={h}
                onClick={() => setHours(h)}
                className={`px-2 py-0.5 rounded text-[10px] font-medium transition ${
                  hours === h
                    ? 'k-btn-primary'
                    : 'k-btn-secondary text-[var(--k-text-muted)]'
                }`}
              >
                {h === 24 ? '24h' : h === 168 ? '7d' : '30d'}
              </button>
            ))}
            <button
              onClick={() => loadMetrics(hours)}
              disabled={metricsLoading}
              className="p-1 rounded k-btn-secondary"
              aria-label="Refresh telemetry history"
            >
              <RefreshCw className={`w-3 h-3 ${metricsLoading ? 'animate-spin' : ''}`} />
            </button>
          </div>
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
          <Sparkline values={cpuVals} color="#e85d2a" label="CPU" />
          <Sparkline values={ramVals} color="#60a5fa" label="Memory" />
          <Sparkline values={diskVals} color="#10b981" label="Disk Used" />
        </div>
      </div>

      {/* Disk SMART Health & Full-Disk Encryption */}
      <div className="rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] p-3 space-y-2.5">
        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            <HardDrive className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            <span className="text-[10px] font-medium text-[var(--k-text-subtle)] uppercase tracking-[0.08em]">
              Disk Health &amp; Encryption
            </span>
          </div>
          <button
            onClick={loadDiskHealth}
            disabled={diskLoading}
            className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-[11px] font-medium k-btn-secondary"
          >
            {diskLoading ? (
              <Loader2 className="w-3 h-3 animate-spin" />
            ) : (
              <RefreshCw className="w-3 h-3" />
            )}
            Inspect
          </button>
        </div>
        {diskHealth && (
          <div className="space-y-2">
            <div className="flex items-center gap-2 text-xs">
              {diskHealth.encryption_status === 'Enabled' ? (
                <ShieldCheck className="w-3.5 h-3.5 text-emerald-400" />
              ) : (
                <ShieldAlert className="w-3.5 h-3.5 text-amber-400" />
              )}
              <span className="font-medium text-[var(--k-text)]">
                Encryption: {diskHealth.encryption_status}
              </span>
              {diskHealth.encryption_details && (
                <span className="text-[var(--k-text-muted)] truncate">· {diskHealth.encryption_details}</span>
              )}
            </div>
            {diskHealth.disks.length > 0 && (
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                {diskHealth.disks.map((d, i) => (
                  <div
                    key={`${d.name}-${i}`}
                    className="rounded-md border border-[var(--k-border)] bg-[var(--k-surface)] p-2 text-xs"
                  >
                    <div className="flex items-center justify-between gap-1.5">
                      <span className="font-medium text-[var(--k-text)] truncate">
                        {d.model || d.name}
                      </span>
                      <span
                        className={`text-[10px] px-1.5 py-0.5 rounded shrink-0 ${
                          d.health_status.toLowerCase().includes('healthy') ||
                          d.health_status.toLowerCase().includes('verified')
                            ? 'bg-emerald-500/15 text-emerald-400'
                            : 'bg-amber-500/15 text-amber-400'
                        }`}
                      >
                        {d.health_status}
                      </span>
                    </div>
                    <div className="text-[10px] text-[var(--k-text-muted)] mt-1 flex flex-wrap gap-2 font-mono tabular-nums">
                      <span>{d.media_type || 'Disk'}</span>
                      {d.size_gb > 0 && <span>{d.size_gb} GB</span>}
                      {d.temperature_c != null && <span>{d.temperature_c}°C</span>}
                      {d.wear_percent != null && <span>Wear {d.wear_percent}%</span>}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </div>

      {/* System Event Logs Viewer */}
      <div className="rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] p-3 space-y-2.5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            <FileWarning className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            <span className="text-[10px] font-medium text-[var(--k-text-subtle)] uppercase tracking-[0.08em]">
              Event Logs
            </span>
          </div>
          <div className="flex items-center gap-1.5">
            <select
              value={eventLevel}
              onChange={(e) => setEventLevel(e.target.value as 'error' | 'warning' | 'all')}
              className="px-2 py-1 rounded-md text-[11px] k-input"
            >
              <option value="error">Errors &amp; Critical</option>
              <option value="warning">Warnings + Errors</option>
              <option value="all">All Levels</option>
            </select>
            <button
              onClick={() => loadEventLogs(eventLevel)}
              disabled={logsLoading}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium k-btn-secondary"
            >
              {logsLoading ? (
                <Loader2 className="w-3 h-3 animate-spin" />
              ) : (
                <Lock className="w-3 h-3" />
              )}
              Fetch
            </button>
          </div>
        </div>
        {eventLogs && (
          <div className="space-y-1.5 max-h-64 overflow-y-auto">
            <div className="text-[10px] text-[var(--k-text-subtle)] font-mono">
              {eventLogs.log_source} · {eventLogs.entries.length} entries
            </div>
            {eventLogs.entries.length === 0 ? (
              <div className="text-xs text-[var(--k-text-muted)] py-3 text-center">
                No matching events found.
              </div>
            ) : (
              eventLogs.entries.map((ev, i) => (
                <div
                  key={`${ev.timestamp}-${i}`}
                  className="p-2 rounded-md bg-[var(--k-surface)] border border-[var(--k-border-subtle)] text-xs"
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <span
                      className={`text-[10px] uppercase px-1.5 py-0.5 rounded font-medium ${
                        ev.level === 'critical' || ev.level === 'error'
                          ? 'bg-red-500/15 text-red-400'
                          : ev.level === 'warning'
                            ? 'bg-amber-500/15 text-amber-400'
                            : 'bg-[var(--k-surface-2)] text-[var(--k-text-muted)]'
                      }`}
                    >
                      {ev.level}
                    </span>
                    <span className="font-medium text-[var(--k-text)]">{ev.source}</span>
                    {ev.event_id && (
                      <span className="font-mono text-[10px] text-[var(--k-text-subtle)]">#{ev.event_id}</span>
                    )}
                    <span className="text-[10px] text-[var(--k-text-subtle)] ml-auto font-mono tabular-nums">{ev.timestamp}</span>
                  </div>
                  <div className="text-[var(--k-text-muted)] mt-1 break-words">{ev.message}</div>
                </div>
              ))
            )}
          </div>
        )}
      </div>
    </div>
  );
};
