import React, { useEffect, useMemo, useState } from 'react';
import {
  PackageCheck,
  RefreshCw,
  Download,
  Cog,
  Play,
  Square,
  RotateCw,
  FileCode2,
  Plus,
  Trash2,
  CheckCircle2,
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  Search,
  Terminal,
} from 'lucide-react';
import { api } from '../lib/api';
import {
  BulkDeviceOutcome,
  DevicePatchCacheEntry,
  DeviceSummary,
  PatchInstallResult,
  SavedScriptRecord,
  ScriptRunResult,
  ServiceInfo,
} from '../lib/types';

interface RmmPanelProps {
  devices: DeviceSummary[];
  onToast: (msg: string) => void;
  onRebootDevice: (device: DeviceSummary) => void;
}

type RmmSubTab = 'patches' | 'services' | 'scripts';

export const RmmPanel: React.FC<RmmPanelProps> = ({
  devices,
  onToast,
  onRebootDevice,
}) => {
  const [subTab, setSubTab] = useState<RmmSubTab>('patches');

  const permanentDevices = useMemo(
    () => devices.filter((d) => d.access_mode === 'permanent'),
    [devices]
  );
  const onlinePermanent = useMemo(
    () => permanentDevices.filter((d) => d.online),
    [permanentDevices]
  );
  const groups = useMemo(() => {
    const s = new Set<string>();
    permanentDevices.forEach((d) => {
      if (d.group && d.group.trim()) s.add(d.group.trim());
    });
    return Array.from(s).sort();
  }, [permanentDevices]);

  // --- Patch Management state ---
  const [patchCaches, setPatchCaches] = useState<Record<string, DevicePatchCacheEntry>>({});
  const [scanningIds, setScanningIds] = useState<Record<string, boolean>>({});
  const [installingId, setInstallingId] = useState<string | null>(null);
  const [expandedPatchDev, setExpandedPatchDev] = useState<string | null>(null);
  const [selectedPkgs, setSelectedPkgs] = useState<Record<string, string[]>>({});
  const [lastInstallOutput, setLastInstallOutput] = useState<{
    deviceName: string;
    result: PatchInstallResult;
  } | null>(null);

  // --- Services state ---
  const [svcDeviceId, setSvcDeviceId] = useState<string>('');
  const [services, setServices] = useState<ServiceInfo[]>([]);
  const [svcLoading, setSvcLoading] = useState(false);
  const [svcFilter, setSvcFilter] = useState('');
  const [svcBusyName, setSvcBusyName] = useState<string | null>(null);

  // --- Saved Scripts state ---
  const [scripts, setScripts] = useState<SavedScriptRecord[]>([]);
  const [selectedScriptId, setSelectedScriptId] = useState<string>('');
  const [editingScript, setEditingScript] = useState<{
    id?: string;
    name: string;
    description: string;
    shell: string;
    os_target: string;
    body: string;
  } | null>(null);
  const [scriptTarget, setScriptTarget] = useState<string>('all_online');
  const [scriptRunning, setScriptRunning] = useState(false);
  const [scriptResults, setScriptResults] = useState<
    Array<{
      device_id: string;
      device_name: string;
      ok: boolean;
      message: string;
      result?: ScriptRunResult;
    }>
  >([]);

  const loadPatchCaches = async () => {
    try {
      const list = await api.listPatchCaches();
      const map: Record<string, DevicePatchCacheEntry> = {};
      for (const item of list) map[item.device_id] = item;
      setPatchCaches(map);
    } catch {
      // ignore transient error
    }
  };

  const loadScripts = async () => {
    try {
      const list = await api.listScripts();
      setScripts(list);
      if (!selectedScriptId && list.length > 0) {
        setSelectedScriptId(list[0].id);
      }
    } catch {
      // ignore
    }
  };

  useEffect(() => {
    void loadPatchCaches();
    void loadScripts();
  }, []);

  useEffect(() => {
    if (!svcDeviceId && onlinePermanent.length > 0) {
      setSvcDeviceId(onlinePermanent[0].device_id);
    }
  }, [onlinePermanent, svcDeviceId]);

  const loadServicesFor = async (deviceId: string) => {
    if (!deviceId) return;
    setSvcLoading(true);
    try {
      const list = await api.listDeviceServices(deviceId);
      setServices(list);
    } catch (err) {
      setServices([]);
      onToast(err instanceof Error ? err.message : 'Failed to list services');
    } finally {
      setSvcLoading(false);
    }
  };

  useEffect(() => {
    if (subTab === 'services' && svcDeviceId) {
      void loadServicesFor(svcDeviceId);
    }
  }, [subTab, svcDeviceId]);

  const handleScanDevice = async (dev: DeviceSummary) => {
    setScanningIds((p) => ({ ...p, [dev.device_id]: true }));
    try {
      const report = await api.scanDevicePatches(dev.device_id);
      setPatchCaches((prev) => ({
        ...prev,
        [dev.device_id]: {
          device_id: dev.device_id,
          checked_at: report.checked_at,
          pending_count: report.updates.length,
          security_count: report.updates.filter((u) => u.is_security).length,
          reboot_required: report.reboot_required,
          report,
        },
      }));
      onToast(`${dev.name}: ${report.updates.length} update(s) found`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : `Scan failed on ${dev.name}`);
    } finally {
      setScanningIds((p) => ({ ...p, [dev.device_id]: false }));
    }
  };

  const handleScanAllOnline = async () => {
    if (onlinePermanent.length === 0) {
      onToast('No online devices to scan');
      return;
    }
    const ids = onlinePermanent.map((d) => d.device_id);
    const nextBusy: Record<string, boolean> = {};
    ids.forEach((id) => (nextBusy[id] = true));
    setScanningIds((p) => ({ ...p, ...nextBusy }));
    try {
      const res = await api.bulkDeviceAction(ids, 'scan_patches');
      await loadPatchCaches();
      onToast(`Patch scan finished: ${res.succeeded}/${res.total} online devices scanned`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Bulk patch scan failed');
    } finally {
      setScanningIds({});
    }
  };

  const handleInstallPatches = async (
    dev: DeviceSummary,
    packages: string[],
    includeOs: boolean
  ) => {
    setInstallingId(dev.device_id);
    try {
      const result = await api.installDevicePatches(dev.device_id, packages, includeOs);
      setLastInstallOutput({ deviceName: dev.name, result });
      onToast(`${dev.name}: ${result.summary}`);
      setTimeout(() => void loadPatchCaches(), 2500);
    } catch (err) {
      onToast(err instanceof Error ? err.message : `Install failed on ${dev.name}`);
    } finally {
      setInstallingId(null);
    }
  };

  const handleServiceAction = async (
    name: string,
    action: 'start' | 'stop' | 'restart'
  ) => {
    if (!svcDeviceId) return;
    setSvcBusyName(name);
    try {
      const res = await api.controlDeviceService(svcDeviceId, name, action);
      onToast(res.message || `${action} ${name} succeeded`);
      await loadServicesFor(svcDeviceId);
    } catch (err) {
      onToast(err instanceof Error ? err.message : `Failed to ${action} ${name}`);
    } finally {
      setSvcBusyName(null);
    }
  };

  const handleSaveScript = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!editingScript) return;
    try {
      const saved = editingScript.id
        ? await api.updateScript(editingScript.id, {
            name: editingScript.name,
            description: editingScript.description,
            shell: editingScript.shell,
            os_target: editingScript.os_target,
            body: editingScript.body,
          })
        : await api.createScript({
            name: editingScript.name,
            description: editingScript.description,
            shell: editingScript.shell,
            os_target: editingScript.os_target,
            body: editingScript.body,
          });
      setEditingScript(null);
      await loadScripts();
      setSelectedScriptId(saved.id);
      onToast(`Saved script "${saved.name}"`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to save script');
    }
  };

  const handleDeleteScript = async (scr: SavedScriptRecord) => {
    if (!window.confirm(`Delete saved script "${scr.name}"?`)) return;
    try {
      await api.deleteScript(scr.id);
      await loadScripts();
      if (selectedScriptId === scr.id) setSelectedScriptId('');
      onToast(`Deleted "${scr.name}"`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to delete script');
    }
  };

  const handleRunSelectedScript = async () => {
    const scr = scripts.find((s) => s.id === selectedScriptId);
    if (!scr) {
      onToast('Select a script first');
      return;
    }
    let targets: DeviceSummary[] = [];
    if (scriptTarget === 'all_online') {
      targets = onlinePermanent;
    } else if (scriptTarget.startsWith('group:')) {
      const g = scriptTarget.slice('group:'.length);
      targets = onlinePermanent.filter((d) => (d.group || '').trim() === g);
    } else {
      const found = onlinePermanent.find((d) => d.device_id === scriptTarget);
      if (found) targets = [found];
    }
    if (targets.length === 0) {
      onToast('No online devices match the selected target');
      return;
    }
    setScriptRunning(true);
    setScriptResults([]);
    try {
      if (targets.length === 1) {
        const res = await api.runDeviceScript(targets[0].device_id, { script_id: scr.id });
        setScriptResults([
          {
            device_id: targets[0].device_id,
            device_name: targets[0].name,
            ok: res.ok,
            message: res.ok ? `Exit 0 (${res.duration_ms}ms)` : `Exit ${res.exit_code}`,
            result: res,
          },
        ]);
      } else {
        const bulk = await api.bulkDeviceAction(
          targets.map((t) => t.device_id),
          'run_script',
          scr.id
        );
        setScriptResults(
          bulk.results.map((r: BulkDeviceOutcome) => ({
            device_id: r.device_id,
            device_name: r.device_name,
            ok: r.ok,
            message: r.message,
            result: (r.data as ScriptRunResult | undefined) || undefined,
          }))
        );
      }
      onToast(`Finished running "${scr.name}" on ${targets.length} device(s)`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Script execution failed');
    } finally {
      setScriptRunning(false);
    }
  };

  const filteredServices = useMemo(() => {
    const q = svcFilter.trim().toLowerCase();
    if (!q) return services;
    return services.filter(
      (s) =>
        s.name.toLowerCase().includes(q) ||
        s.display_name.toLowerCase().includes(q) ||
        s.status.toLowerCase().includes(q)
    );
  }, [services, svcFilter]);

  const totalPendingPatches = Object.values(patchCaches).reduce(
    (sum, c) => sum + (c.pending_count || 0),
    0
  );
  const totalRebootNeeded = Object.values(patchCaches).filter((c) => c.reboot_required).length;

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-base font-semibold">Patches & RMM Automation</h1>
          <p className="text-xs text-[var(--k-text-muted)]">
            Cross-platform patch management (winget / Windows Update / brew / apt / dnf), live OS services, and saved fleet scripts.
          </p>
        </div>
        <div className="inline-flex items-center gap-1 p-1 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)]">
          {(
            [
              ['patches', 'Patch Management', PackageCheck],
              ['services', 'Services Manager', Cog],
              ['scripts', 'Saved Scripts', FileCode2],
            ] as const
          ).map(([id, label, Icon]) => (
            <button
              key={id}
              onClick={() => setSubTab(id)}
              className={`px-3 py-1.5 rounded-md text-xs font-medium inline-flex items-center gap-1.5 transition-colors ${
                subTab === id
                  ? 'bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)]'
                  : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
              }`}
            >
              <Icon className="w-3.5 h-3.5" />
              {label}
            </button>
          ))}
        </div>
      </div>

      {/* ---------------- PATCH MANAGEMENT ---------------- */}
      {subTab === 'patches' && (
        <div className="space-y-4">
          <div className="flex flex-wrap items-center justify-between gap-2 p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)]">
            <div className="flex flex-wrap items-center gap-4 text-xs">
              <div>
                <span className="text-[var(--k-text-muted)]">Online Fleet: </span>
                <span className="font-semibold font-mono">{onlinePermanent.length}/{permanentDevices.length}</span>
              </div>
              <div>
                <span className="text-[var(--k-text-muted)]">Pending Updates: </span>
                <span className={`font-semibold font-mono ${totalPendingPatches > 0 ? 'text-amber-400' : 'text-emerald-400'}`}>
                  {totalPendingPatches}
                </span>
              </div>
              {totalRebootNeeded > 0 && (
                <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-amber-500/15 text-amber-400 border border-amber-500/30 font-medium text-[11px]">
                  <AlertTriangle className="w-3 h-3" />
                  {totalRebootNeeded} reboot pending
                </span>
              )}
            </div>
            <button
              onClick={handleScanAllOnline}
              disabled={onlinePermanent.length === 0 || Object.values(scanningIds).some(Boolean)}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] disabled:opacity-50 text-[var(--k-accent-fg)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              <RefreshCw
                className={`w-3.5 h-3.5 ${Object.values(scanningIds).some(Boolean) ? 'animate-spin' : ''}`}
              />
              Scan All Online ({onlinePermanent.length})
            </button>
          </div>

          {lastInstallOutput && (
            <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-2">
              <div className="flex items-center justify-between">
                <div className="text-xs font-semibold flex items-center gap-1.5">
                  <Terminal className="w-3.5 h-3.5 text-emerald-400" />
                  Patch Output — {lastInstallOutput.deviceName}: {lastInstallOutput.result.summary}
                </div>
                <button
                  onClick={() => setLastInstallOutput(null)}
                  className="text-[11px] text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                >
                  Dismiss
                </button>
              </div>
              {lastInstallOutput.result.output && (
                <pre className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-[11px] font-mono max-h-44 overflow-auto whitespace-pre-wrap">
                  {lastInstallOutput.result.output}
                </pre>
              )}
            </div>
          )}

          <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] overflow-hidden">
            {permanentDevices.length === 0 ? (
              <div className="p-8 text-center text-xs text-[var(--k-text-muted)]">
                No enrolled Host Agents yet. Install Kestrel Host Agent on your PCs/Macs/Linux servers to manage patches here.
              </div>
            ) : (
              <div className="divide-y divide-[var(--k-border)]">
                {permanentDevices.map((dev) => {
                  const cache = patchCaches[dev.device_id];
                  const isScanning = Boolean(scanningIds[dev.device_id]);
                  const isInstalling = installingId === dev.device_id;
                  const isOpen = expandedPatchDev === dev.device_id;
                  const updates = cache?.report?.updates || [];
                  const chosen = selectedPkgs[dev.device_id] || [];

                  return (
                    <div key={dev.device_id} className="p-3.5 space-y-2.5">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex items-center gap-2.5 min-w-0">
                          <button
                            onClick={() => setExpandedPatchDev(isOpen ? null : dev.device_id)}
                            className="p-1 rounded hover:bg-[var(--k-surface-2)] text-[var(--k-text-muted)]"
                            title="Expand pending updates"
                          >
                            {isOpen ? (
                              <ChevronDown className="w-4 h-4" />
                            ) : (
                              <ChevronRight className="w-4 h-4" />
                            )}
                          </button>
                          <span
                            className={`w-2 h-2 rounded-full shrink-0 ${
                              dev.online ? 'bg-emerald-500' : 'bg-zinc-600'
                            }`}
                          />
                          <div className="min-w-0">
                            <div className="flex items-center gap-2">
                              <span className="text-sm font-medium truncate">{dev.name}</span>
                              <span className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)] capitalize">
                                {dev.os}
                              </span>
                              {dev.group && (
                                <span className="text-[10px] px-1.5 py-0.5 rounded bg-sky-500/10 text-sky-400 border border-sky-500/20">
                                  {dev.group}
                                </span>
                              )}
                            </div>
                            <div className="text-[11px] text-[var(--k-text-muted)] font-mono">
                              {cache
                                ? `${cache.report?.package_manager || 'Packages'} • Scanned ${new Date(cache.checked_at).toLocaleString()}`
                                : 'Never scanned'}
                            </div>
                          </div>
                        </div>

                        <div className="flex flex-wrap items-center gap-2">
                          {cache ? (
                            cache.pending_count === 0 ? (
                              <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-emerald-500/10 text-emerald-400 border border-emerald-500/20 text-[11px] font-medium">
                                <CheckCircle2 className="w-3 h-3" /> Up to date
                              </span>
                            ) : (
                              <span className="inline-flex items-center gap-1 px-2 py-0.5 rounded-md bg-amber-500/15 text-amber-400 border border-amber-500/30 text-[11px] font-medium">
                                {cache.pending_count} pending
                                {cache.security_count > 0 && ` (${cache.security_count} security)`}
                              </span>
                            )
                          ) : null}

                          {cache?.reboot_required && dev.online && (
                            <button
                              onClick={() => onRebootDevice(dev)}
                              className="px-2.5 py-1 rounded-md bg-amber-500/15 hover:bg-amber-500/25 text-amber-400 border border-amber-500/30 text-[11px] font-medium inline-flex items-center gap-1"
                            >
                              <RotateCw className="w-3 h-3" /> Reboot Required
                            </button>
                          )}

                          <button
                            onClick={() => handleScanDevice(dev)}
                            disabled={!dev.online || isScanning}
                            className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] disabled:opacity-40 border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
                          >
                            <RefreshCw className={`w-3 h-3 ${isScanning ? 'animate-spin' : ''}`} />
                            Scan
                          </button>
                          <button
                            onClick={() => handleInstallPatches(dev, [], true)}
                            disabled={!dev.online || isInstalling}
                            className="px-2.5 py-1 rounded-md bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] disabled:opacity-40 text-[var(--k-accent-fg)] text-[11px] font-medium inline-flex items-center gap-1"
                          >
                            <Download className="w-3 h-3" />
                            {isInstalling ? 'Installing…' : 'Install All'}
                          </button>
                        </div>
                      </div>

                      {isOpen && (
                        <div className="pl-7 space-y-2">
                          {cache?.report?.note && (
                            <div className="text-[11px] text-[var(--k-text-muted)]">
                              Note: {cache.report.note}
                            </div>
                          )}
                          {updates.length === 0 ? (
                            <div className="text-xs text-[var(--k-text-muted)] py-1">
                              {cache
                                ? 'No pending updates detected.'
                                : 'Click Scan to check for pending OS & package updates.'}
                            </div>
                          ) : (
                            <>
                              <div className="max-h-56 overflow-y-auto rounded-lg border border-[var(--k-border)] bg-[var(--k-bg)] divide-y divide-[var(--k-border)]">
                                {updates.map((u) => {
                                  const checked = chosen.includes(u.id);
                                  return (
                                    <label
                                      key={`${u.source}:${u.id}`}
                                      className="flex items-center justify-between gap-3 px-3 py-2 text-xs hover:bg-[var(--k-surface)] cursor-pointer"
                                    >
                                      <div className="flex items-center gap-2.5 min-w-0">
                                        <input
                                          type="checkbox"
                                          checked={checked}
                                          onChange={(e) => {
                                            setSelectedPkgs((prev) => {
                                              const cur = prev[dev.device_id] || [];
                                              return {
                                                ...prev,
                                                [dev.device_id]: e.target.checked
                                                  ? [...cur, u.id]
                                                  : cur.filter((x) => x !== u.id),
                                              };
                                            });
                                          }}
                                        />
                                        <div className="min-w-0">
                                          <div className="font-medium truncate">
                                            {u.name}
                                            {u.is_security && (
                                              <span className="ml-1.5 text-[10px] px-1.5 py-0.5 rounded bg-red-500/15 text-red-400 border border-red-500/30">
                                                Security
                                              </span>
                                            )}
                                          </div>
                                          <div className="text-[10px] font-mono text-[var(--k-text-muted)] truncate">
                                            {u.id} • {u.source}
                                          </div>
                                        </div>
                                      </div>
                                      <div className="text-[11px] font-mono text-[var(--k-text-muted)] shrink-0">
                                        {u.current_version} →{' '}
                                        <span className="text-emerald-400">{u.available_version}</span>
                                      </div>
                                    </label>
                                  );
                                })}
                              </div>
                              {chosen.length > 0 && (
                                <button
                                  onClick={() => handleInstallPatches(dev, chosen, false)}
                                  disabled={!dev.online || isInstalling}
                                  className="px-3 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 text-white text-xs font-medium inline-flex items-center gap-1.5"
                                >
                                  <Download className="w-3.5 h-3.5" />
                                  Install Selected ({chosen.length})
                                </button>
                              )}
                            </>
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}

      {/* ---------------- SERVICES MANAGER ---------------- */}
      {subTab === 'services' && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2.5 p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)]">
            <select
              value={svcDeviceId}
              onChange={(e) => setSvcDeviceId(e.target.value)}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs min-w-[200px]"
            >
              {onlinePermanent.length === 0 && <option value="">No online devices</option>}
              {onlinePermanent.map((d) => (
                <option key={d.device_id} value={d.device_id}>
                  {d.name} ({d.os})
                </option>
              ))}
            </select>
            <div className="relative flex-1 min-w-[200px]">
              <Search className="w-3.5 h-3.5 text-[var(--k-text-muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
              <input
                value={svcFilter}
                onChange={(e) => setSvcFilter(e.target.value)}
                placeholder="Filter services by name or status..."
                className="w-full pl-8 pr-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
              />
            </div>
            <button
              onClick={() => void loadServicesFor(svcDeviceId)}
              disabled={!svcDeviceId || svcLoading}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${svcLoading ? 'animate-spin' : ''}`} />
              Refresh ({filteredServices.length})
            </button>
          </div>

          <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] overflow-hidden">
            {svcLoading ? (
              <div className="p-8 text-center text-xs text-[var(--k-text-muted)]">
                Loading services…
              </div>
            ) : filteredServices.length === 0 ? (
              <div className="p-8 text-center text-xs text-[var(--k-text-muted)]">
                {onlinePermanent.length === 0
                  ? 'No online devices available.'
                  : 'No services match your filter.'}
              </div>
            ) : (
              <div className="max-h-[540px] overflow-y-auto divide-y divide-[var(--k-border)]">
                {filteredServices.map((svc) => {
                  const isRunning = svc.status.toLowerCase().startsWith('running');
                  const busy = svcBusyName === svc.name;
                  return (
                    <div
                      key={svc.name}
                      className="px-3.5 py-2.5 flex items-center justify-between gap-3 text-xs hover:bg-[var(--k-surface-2)]/50"
                    >
                      <div className="min-w-0">
                        <div className="font-medium truncate">{svc.display_name || svc.name}</div>
                        <div className="text-[11px] font-mono text-[var(--k-text-muted)] truncate">
                          {svc.name} • {svc.start_type}
                        </div>
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <span
                          className={`px-2 py-0.5 rounded-md text-[10px] font-medium border ${
                            isRunning
                              ? 'bg-emerald-500/10 text-emerald-400 border-emerald-500/20'
                              : 'bg-[var(--k-surface-2)] text-[var(--k-text-muted)] border-[var(--k-border)]'
                          }`}
                        >
                          {svc.status}
                        </span>
                        {!isRunning ? (
                          <button
                            onClick={() => handleServiceAction(svc.name, 'start')}
                            disabled={busy}
                            title="Start service"
                            className="p-1.5 rounded-md bg-emerald-500/10 hover:bg-emerald-500/20 text-emerald-400 border border-emerald-500/20 disabled:opacity-40"
                          >
                            <Play className="w-3 h-3" />
                          </button>
                        ) : (
                          <>
                            <button
                              onClick={() => handleServiceAction(svc.name, 'restart')}
                              disabled={busy}
                              title="Restart service"
                              className="p-1.5 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] disabled:opacity-40"
                            >
                              <RotateCw className={`w-3 h-3 ${busy ? 'animate-spin' : ''}`} />
                            </button>
                            <button
                              onClick={() => handleServiceAction(svc.name, 'stop')}
                              disabled={busy}
                              title="Stop service"
                              className="p-1.5 rounded-md bg-red-500/10 hover:bg-red-500/20 text-red-400 border border-red-500/20 disabled:opacity-40"
                            >
                              <Square className="w-3 h-3" />
                            </button>
                          </>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}

      {/* ---------------- SAVED SCRIPT LIBRARY & RUNNER ---------------- */}
      {subTab === 'scripts' && (
        <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
          <div className="lg:col-span-4 space-y-2.5">
            <div className="flex items-center justify-between">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-[var(--k-text-muted)]">
                Script Library ({scripts.length})
              </h2>
              <button
                onClick={() =>
                  setEditingScript({
                    name: '',
                    description: '',
                    shell: 'powershell',
                    os_target: 'windows',
                    body: '',
                  })
                }
                className="px-2.5 py-1 rounded-md bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] text-[11px] font-medium inline-flex items-center gap-1"
              >
                <Plus className="w-3 h-3" /> New Script
              </button>
            </div>

            <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] divide-y divide-[var(--k-border)] overflow-hidden">
              {scripts.map((s) => (
                <div
                  key={s.id}
                  onClick={() => {
                    setSelectedScriptId(s.id);
                    setEditingScript(null);
                  }}
                  className={`p-3 cursor-pointer transition-colors ${
                    selectedScriptId === s.id
                      ? 'bg-[var(--k-surface-2)]'
                      : 'hover:bg-[var(--k-surface-2)]/50'
                  }`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="text-xs font-medium truncate">{s.name}</div>
                    <span className="text-[10px] font-mono px-1.5 py-0.5 rounded bg-[var(--k-bg)] border border-[var(--k-border)] text-[var(--k-text-muted)]">
                      {s.shell}
                    </span>
                  </div>
                  {s.description && (
                    <div className="text-[11px] text-[var(--k-text-muted)] mt-0.5 line-clamp-2">
                      {s.description}
                    </div>
                  )}
                </div>
              ))}
            </div>
          </div>

          <div className="lg:col-span-8 space-y-3">
            {editingScript ? (
              <form
                onSubmit={handleSaveScript}
                className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3"
              >
                <div className="text-sm font-semibold">
                  {editingScript.id ? 'Edit Saved Script' : 'Create Saved Script'}
                </div>
                <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
                  <input
                    required
                    value={editingScript.name}
                    onChange={(e) => setEditingScript({ ...editingScript, name: e.target.value })}
                    placeholder="Script name"
                    className="sm:col-span-2 px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  />
                  <select
                    value={editingScript.shell}
                    onChange={(e) => setEditingScript({ ...editingScript, shell: e.target.value })}
                    className="px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  >
                    <option value="powershell">PowerShell</option>
                    <option value="cmd">CMD (Windows)</option>
                    <option value="bash">Bash (Mac/Linux)</option>
                    <option value="sh">POSIX sh</option>
                    <option value="auto">Auto (OS Default)</option>
                  </select>
                </div>
                <input
                  value={editingScript.description}
                  onChange={(e) =>
                    setEditingScript({ ...editingScript, description: e.target.value })
                  }
                  placeholder="Short description (optional)"
                  className="w-full px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                />
                <textarea
                  required
                  rows={8}
                  value={editingScript.body}
                  onChange={(e) => setEditingScript({ ...editingScript, body: e.target.value })}
                  placeholder="Write PowerShell or Bash script body..."
                  className="w-full p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs"
                />
                <div className="flex items-center justify-end gap-2">
                  <button
                    type="button"
                    onClick={() => setEditingScript(null)}
                    className="px-3 py-1.5 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs"
                  >
                    Cancel
                  </button>
                  <button
                    type="submit"
                    className="px-3.5 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] text-xs font-medium"
                  >
                    Save Script
                  </button>
                </div>
              </form>
            ) : (
              (() => {
                const active = scripts.find((s) => s.id === selectedScriptId);
                if (!active) {
                  return (
                    <div className="p-8 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] text-center text-xs text-[var(--k-text-muted)]">
                      Select a script on the left or create a new one.
                    </div>
                  );
                }
                return (
                  <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div>
                        <div className="text-sm font-semibold">{active.name}</div>
                        <div className="text-xs text-[var(--k-text-muted)]">{active.description}</div>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <button
                          onClick={() => setEditingScript({ ...active })}
                          className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px]"
                        >
                          Edit
                        </button>
                        <button
                          onClick={() => handleDeleteScript(active)}
                          className="p-1.5 rounded-md bg-red-500/10 hover:bg-red-500/20 text-red-400 border border-red-500/20"
                          title="Delete script"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>

                    <pre className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] max-h-48 overflow-auto whitespace-pre-wrap">
                      {active.body}
                    </pre>

                    <div className="flex flex-wrap items-center gap-2 pt-1">
                      <select
                        value={scriptTarget}
                        onChange={(e) => setScriptTarget(e.target.value)}
                        className="flex-1 min-w-[200px] px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                      >
                        <option value="all_online">
                          All Online Devices ({onlinePermanent.length})
                        </option>
                        {groups.map((g) => (
                          <option key={g} value={`group:${g}`}>
                            Group: {g}
                          </option>
                        ))}
                        {onlinePermanent.map((d) => (
                          <option key={d.device_id} value={d.device_id}>
                            Device: {d.name} ({d.os})
                          </option>
                        ))}
                      </select>
                      <button
                        onClick={handleRunSelectedScript}
                        disabled={scriptRunning || onlinePermanent.length === 0}
                        className="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 text-white text-xs font-medium inline-flex items-center gap-1.5"
                      >
                        <Play className="w-3.5 h-3.5" />
                        {scriptRunning ? 'Running…' : 'Run Script'}
                      </button>
                    </div>
                  </div>
                );
              })()
            )}

            {scriptResults.length > 0 && (
              <div className="space-y-2.5">
                {scriptResults.map((r) => (
                  <div
                    key={r.device_id}
                    className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-2"
                  >
                    <div className="flex items-center justify-between text-xs">
                      <span className="font-semibold">{r.device_name}</span>
                      <span
                        className={`px-2 py-0.5 rounded text-[10px] font-mono ${
                          r.ok
                            ? 'bg-emerald-500/10 text-emerald-400 border border-emerald-500/20'
                            : 'bg-red-500/10 text-red-400 border border-red-500/20'
                        }`}
                      >
                        {r.message}
                      </span>
                    </div>
                    {r.result?.stdout && (
                      <pre className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] max-h-56 overflow-auto whitespace-pre-wrap">
                        {r.result.stdout}
                      </pre>
                    )}
                    {r.result?.stderr && (
                      <pre className="p-2.5 rounded-lg bg-red-950/30 border border-red-500/20 text-red-300 font-mono text-[11px] max-h-40 overflow-auto whitespace-pre-wrap">
                        {r.result.stderr}
                      </pre>
                    )}
                  </div>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
