import React, { useEffect, useState } from 'react';
import {
  Boxes,
  Download,
  FileSpreadsheet,
  Loader2,
  Plus,
  RefreshCw,
  Search,
  Trash2,
} from 'lucide-react';
import { api } from '../../lib/api';
import { DeviceSummary, FleetSoftwareCacheEntry } from '../../lib/types';

interface SoftwareInventoryTabProps {
  devices: DeviceSummary[];
  canOperate: boolean;
  onToast: (msg: string) => void;
}

export const SoftwareInventoryTab: React.FC<SoftwareInventoryTabProps> = ({
  devices,
  canOperate,
  onToast,
}) => {
  const [query, setQuery] = useState('');
  const [caches, setCaches] = useState<FleetSoftwareCacheEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [scanningId, setScanningId] = useState<string | null>(null);
  const [selectedDeviceId, setSelectedDeviceId] = useState<string>('');
  const [installPkg, setInstallPkg] = useState('');
  const [actionBusy, setActionBusy] = useState<string | null>(null);

  const permanentDevices = devices.filter((d) => d.access_mode === 'permanent');

  const load = async (q = query) => {
    setLoading(true);
    try {
      const list = await api.listSoftwareFleet(q);
      setCaches(list);
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Failed to load software inventory');
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load('');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const handleScanDevice = async (deviceId: string) => {
    setScanningId(deviceId);
    try {
      const rep = await api.scanDeviceSoftware(deviceId);
      onToast(`Indexed ${rep.items.length} installed apps (${rep.package_manager})`);
      await load(query);
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Software scan failed');
    } finally {
      setScanningId(null);
    }
  };

  const handleSoftwareAction = async (
    deviceId: string,
    action: 'install' | 'uninstall',
    packageId: string
  ) => {
    if (!packageId.trim()) return;
    setActionBusy(`${deviceId}:${packageId}`);
    try {
      const res = await api.deviceSoftwareAction(deviceId, action, packageId.trim());
      onToast(res.summary);
      if (action === 'install') setInstallPkg('');
      if (res.ok) await handleScanDevice(deviceId);
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Package action failed');
    } finally {
      setActionBusy(null);
    }
  };

  const handleExport = async (format: 'csv' | 'json') => {
    try {
      const text = await api.exportFleetAssets(format);
      const blob = new Blob([text], {
        type: format === 'csv' ? 'text/csv;charset=utf-8' : 'application/json;charset=utf-8',
      });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `kestrel-fleet-assets.${format}`;
      a.style.display = 'none';
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
      onToast(`Exported fleet inventory (${format.toUpperCase()})`);
    } catch (e) {
      onToast(e instanceof Error ? e.message : 'Export failed');
    }
  };

  const cacheByDevice = new Map(caches.map((c) => [c.device_id, c]));

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            load(query);
          }}
          className="flex items-center gap-2 flex-1 min-w-[240px]"
        >
          <div className="relative flex-1 max-w-md">
            <Search className="w-3.5 h-3.5 text-[var(--k-text-subtle)] absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search installed software across all PCs (e.g. Chrome, 7-Zip, Git)…"
              className="w-full pl-8 pr-3 py-1.5 rounded-md text-xs k-input"
            />
          </div>
          <button
            type="submit"
            disabled={loading}
            className="px-3 py-1.5 rounded-md text-xs font-medium k-btn-secondary"
          >
            Search
          </button>
        </form>

        <div className="flex items-center gap-1.5">
          <button
            onClick={() => handleExport('csv')}
            className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium k-btn-secondary"
          >
            <FileSpreadsheet className="w-3.5 h-3.5 text-emerald-400" />
            Export CSV
          </button>
          <button
            onClick={() => handleExport('json')}
            className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium k-btn-secondary"
          >
            <Download className="w-3.5 h-3.5 text-[var(--k-accent)]" />
            Export JSON
          </button>
        </div>
      </div>

      {canOperate && (
        <div className="rounded-lg k-panel p-3 flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-[var(--k-text-muted)]">Remote Package Install:</span>
          <select
            value={selectedDeviceId}
            onChange={(e) => setSelectedDeviceId(e.target.value)}
            className="px-2.5 py-1.5 rounded-md text-xs k-input"
          >
            <option value="">Select online host…</option>
            {permanentDevices
              .filter((d) => d.online)
              .map((d) => (
                <option key={d.device_id} value={d.device_id}>
                  {d.name} ({d.os})
                </option>
              ))}
          </select>
          <input
            value={installPkg}
            onChange={(e) => setInstallPkg(e.target.value)}
            placeholder="Package ID (winget: 7zip.7zip · brew: ripgrep · apt: htop)"
            className="flex-1 min-w-[220px] px-3 py-1.5 rounded-md text-xs font-mono k-input"
          />
          <button
            disabled={!selectedDeviceId || !installPkg.trim() || actionBusy !== null}
            onClick={() => handleSoftwareAction(selectedDeviceId, 'install', installPkg)}
            className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs font-medium k-btn-primary disabled:opacity-40"
          >
            <Plus className="w-3.5 h-3.5" />
            Install
          </button>
        </div>
      )}

      <div className="space-y-3">
        {permanentDevices.map((dev) => {
          const entry = cacheByDevice.get(dev.device_id);
          const items = entry?.report?.items || [];
          const isScanning = scanningId === dev.device_id;
          return (
            <div
              key={dev.device_id}
              className="rounded-lg k-panel overflow-hidden"
            >
              <div className="px-4 py-2.5 border-b border-[var(--k-border)] bg-[var(--k-rail)]/40 flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Boxes className="w-4 h-4 text-[var(--k-accent)]" />
                  <span className="text-[13px] font-semibold text-[var(--k-text)]">{dev.name}</span>
                  <span className="text-[11px] text-[var(--k-text-muted)] font-mono tabular-nums">
                    {entry
                      ? `${query.trim() ? `${items.length} matching / ` : ''}${entry.item_count} apps · ${entry.package_manager}`
                      : 'Not scanned yet'}
                  </span>
                </div>
                <button
                  disabled={!dev.online || isScanning}
                  onClick={() => handleScanDevice(dev.device_id)}
                  className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-xs font-medium k-btn-secondary disabled:opacity-40"
                >
                  {isScanning ? (
                    <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  ) : (
                    <RefreshCw className="w-3.5 h-3.5" />
                  )}
                  Scan Apps
                </button>
              </div>
              {items.length > 0 && (
                <div className="max-h-60 overflow-y-auto divide-y divide-[var(--k-border-subtle)]">
                  {items.slice(0, 100).map((app, idx) => (
                    <div
                      key={`${app.name}-${app.version}-${idx}`}
                      className="px-4 py-2 flex items-center justify-between gap-3 text-xs hover:bg-[var(--k-surface-2)]/40 transition-colors"
                    >
                      <div className="min-w-0">
                        <div className="text-[var(--k-text)] font-medium truncate">{app.name}</div>
                        <div className="text-[11px] text-[var(--k-text-subtle)] truncate">
                          {app.publisher || app.source}
                          {app.package_id ? ` · ${app.package_id}` : ''}
                        </div>
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <span className="font-mono text-[11px] text-[var(--k-text-muted)] tabular-nums">
                          {app.version || '—'}
                        </span>
                        {canOperate && dev.online && app.package_id && (
                          <button
                            disabled={actionBusy !== null}
                            onClick={() =>
                              handleSoftwareAction(dev.device_id, 'uninstall', app.package_id)
                            }
                            className="p-1 rounded text-[var(--k-text-subtle)] hover:text-red-400 hover:bg-red-500/10 transition"
                            title={`Uninstall ${app.package_id}`}
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </button>
                        )}
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
};
