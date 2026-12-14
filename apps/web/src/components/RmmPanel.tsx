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
  Copy,
  Check,
  Shield,
  Zap,
  Monitor,
  Laptop,
  Server,
  MonitorPlay,
  Loader2,
} from 'lucide-react';
import { api } from '../lib/api';
import { copyText } from '../lib/clipboard';
import {
  BulkDeviceOutcome,
  DevicePatchCacheEntry,
  DeviceSummary,
  PatchInstallResult,
  SavedScriptRecord,
  ScriptRunResult,
  ServiceInfo,
} from '../lib/types';

export interface RmmBackgroundStatus {
  runningCount: number;
  label: string;
}

interface RmmPanelProps {
  devices: DeviceSummary[];
  focusDeviceId?: string | null;
  focusNonce?: number;
  onToast: (msg: string) => void;
  onRebootDevice: (device: DeviceSummary) => void;
  onConnectDevice: (device: DeviceSummary) => void;
  onPatchCacheChange?: (map: Record<string, DevicePatchCacheEntry>) => void;
  onActivityChange?: (status: RmmBackgroundStatus) => void;
}

type RmmSubTab = 'patches' | 'services' | 'scripts';
type PatchCardFilter = 'all' | 'pending' | 'up_to_date' | 'reboot';
type ServiceStatusFilter = 'all' | 'running' | 'stopped';

function formatRelativeTime(iso: string): string {
  const ts = new Date(iso).getTime();
  if (Number.isNaN(ts)) return iso;
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return 'Just now';
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h ago`;
  return `${Math.floor(diffSec / 86400)}d ago`;
}

function OsIcon({ os, className = 'w-3.5 h-3.5' }: { os: DeviceSummary['os']; className?: string }) {
  if (os === 'macos') return <Laptop className={className} />;
  if (os === 'linux') return <Server className={className} />;
  return <Monitor className={className} />;
}

function isProtectedService(name: string): boolean {
  const lower = name.trim().toLowerCase();
  return (
    lower.includes('kestrelagent') ||
    lower.includes('kestrel-agent') ||
    lower.includes('io.kestrel.agent')
  );
}

function scriptMatchesDevice(shell: string, osTarget: string, dev: DeviceSummary): boolean {
  const t = (osTarget || 'all').toLowerCase();
  const sh = (shell || 'auto').toLowerCase();
  if (t === 'windows' || sh === 'powershell' || sh === 'cmd') return dev.os === 'windows';
  if (t === 'unix' || sh === 'bash' || sh === 'sh') return dev.os === 'macos' || dev.os === 'linux';
  if (t === 'macos') return dev.os === 'macos';
  if (t === 'linux') return dev.os === 'linux';
  return true;
}

function osTargetLabel(shell: string, osTarget: string): string {
  const t = (osTarget || 'all').toLowerCase();
  const sh = (shell || 'auto').toLowerCase();
  if (t === 'windows' || sh === 'powershell' || sh === 'cmd') return 'Windows';
  if (t === 'unix' || sh === 'bash' || sh === 'sh') return 'macOS / Linux';
  if (t === 'macos') return 'macOS';
  if (t === 'linux') return 'Linux';
  return 'All OS';
}

export const RmmPanel: React.FC<RmmPanelProps> = ({
  devices,
  focusDeviceId,
  focusNonce = 0,
  onToast,
  onRebootDevice,
  onConnectDevice,
  onPatchCacheChange,
  onActivityChange,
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

  // --- Patch Management state (persists across Dashboard tab switches!) ---
  const [patchCaches, setPatchCaches] = useState<Record<string, DevicePatchCacheEntry>>({});
  const [patchCardFilter, setPatchCardFilter] = useState<PatchCardFilter>('all');
  const [patchDeviceSearch, setPatchDeviceSearch] = useState('');
  const [scanningIds, setScanningIds] = useState<Record<string, boolean>>({});
  const [installingIds, setInstallingIds] = useState<Record<string, boolean>>({});
  const [expandedPatchDev, setExpandedPatchDev] = useState<string | null>(null);
  const [pkgFilterByDev, setPkgFilterByDev] = useState<Record<string, string>>({});
  const [selectedPkgs, setSelectedPkgs] = useState<Record<string, string[]>>({});
  const [lastInstallOutput, setLastInstallOutput] = useState<{
    deviceName: string;
    result: PatchInstallResult;
  } | null>(null);
  const [copiedId, setCopiedId] = useState<string | null>(null);

  // --- Services state ---
  const [svcDeviceId, setSvcDeviceId] = useState<string>('');
  const [services, setServices] = useState<ServiceInfo[]>([]);
  const [svcLoading, setSvcLoading] = useState(false);
  const [svcFilter, setSvcFilter] = useState('');
  const [svcStatusFilter, setSvcStatusFilter] = useState<ServiceStatusFilter>('all');
  const [svcBusyName, setSvcBusyName] = useState<string | null>(null);

  // --- Saved Scripts & Quick Run state ---
  const [scripts, setScripts] = useState<SavedScriptRecord[]>([]);
  const [selectedScriptId, setSelectedScriptId] = useState<string>('');
  const [quickRunMode, setQuickRunMode] = useState(false);
  const [quickShell, setQuickShell] = useState('auto');
  const [quickBody, setQuickBody] = useState('');
  const [editingScript, setEditingScript] = useState<{
    id?: string;
    name: string;
    description: string;
    shell: string;
    os_target: string;
    body: string;
  } | null>(null);
  const [scriptTarget, setScriptTarget] = useState<string>('matching_online');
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

  const updatePatchCaches = (
    updater: (prev: Record<string, DevicePatchCacheEntry>) => Record<string, DevicePatchCacheEntry>
  ) => {
    setPatchCaches((prev) => {
      const next = updater(prev);
      onPatchCacheChange?.(next);
      return next;
    });
  };

  const loadPatchCaches = async () => {
    try {
      const list = await api.listPatchCaches();
      const map: Record<string, DevicePatchCacheEntry> = {};
      for (const item of list) map[item.device_id] = item;
      updatePatchCaches(() => map);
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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Jump cleanly to a specific computer when clicked from a Fleet Dashboard card
  useEffect(() => {
    if (!focusDeviceId || focusNonce === 0) return;
    setExpandedPatchDev(focusDeviceId);
    setSvcDeviceId(focusDeviceId);
    setScriptTarget(focusDeviceId);
    setPatchCardFilter('all');
    setSubTab('patches');
  }, [focusDeviceId, focusNonce]);

  useEffect(() => {
    if (!svcDeviceId && onlinePermanent.length > 0) {
      setSvcDeviceId(onlinePermanent[0].device_id);
    }
  }, [onlinePermanent, svcDeviceId]);

  // Report active background tasks up to Dashboard sidebar badge so users always see running scans/installs
  useEffect(() => {
    const scanCount = Object.values(scanningIds).filter(Boolean).length;
    const instCount = Object.values(installingIds).filter(Boolean).length;
    const total = scanCount + instCount + (scriptRunning ? 1 : 0);
    const parts: string[] = [];
    if (scanCount > 0) parts.push(`Scanning ${scanCount} PC${scanCount > 1 ? 's' : ''}`);
    if (instCount > 0) parts.push(`Installing patches on ${instCount} PC${instCount > 1 ? 's' : ''}`);
    if (scriptRunning) parts.push('Running script');
    onActivityChange?.({ runningCount: total, label: parts.join(' • ') });
  }, [scanningIds, installingIds, scriptRunning, onActivityChange]);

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
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [subTab, svcDeviceId]);

  const copyWithBadge = async (id: string, text: string) => {
    if (await copyText(text)) {
      setCopiedId(id);
      window.setTimeout(() => setCopiedId((cur) => (cur === id ? null : cur)), 1800);
    }
  };

  const handleScanDevice = async (dev: DeviceSummary) => {
    setScanningIds((p) => ({ ...p, [dev.device_id]: true }));
    try {
      const report = await api.scanDevicePatches(dev.device_id);
      updatePatchCaches((prev) => ({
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
      if (report.updates.length > 0) {
        setExpandedPatchDev(dev.device_id);
      }
      onToast(
        report.updates.length > 0
          ? `${dev.name}: ${report.updates.length} update(s) found`
          : `${dev.name}: All software is up to date`
      );
    } catch (err) {
      onToast(err instanceof Error ? err.message : `Scan failed on ${dev.name}`);
    } finally {
      setScanningIds((p) => ({ ...p, [dev.device_id]: false }));
    }
  };

  const handleScanAllOnline = async () => {
    if (onlinePermanent.length === 0) {
      onToast('No online computers to scan');
      return;
    }
    const ids = onlinePermanent.map((d) => d.device_id);
    const nextBusy: Record<string, boolean> = {};
    ids.forEach((id) => (nextBusy[id] = true));
    setScanningIds((p) => ({ ...p, ...nextBusy }));
    try {
      const res = await api.bulkDeviceAction(ids, 'scan_patches');
      await loadPatchCaches();
      onToast(`Scan finished: ${res.succeeded}/${res.total} online computers checked`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Bulk patch scan failed');
    } finally {
      setScanningIds((prev) => {
        const next = { ...prev };
        ids.forEach((id) => delete next[id]);
        return next;
      });
    }
  };

  const handleInstallPatches = async (
    dev: DeviceSummary,
    packages: string[],
    includeOs: boolean
  ) => {
    const cache = patchCaches[dev.device_id];
    const countLabel =
      packages.length > 0
        ? `${packages.length} selected update(s)`
        : cache?.pending_count
        ? `all ${cache.pending_count} pending updates`
        : 'all available updates';
    if (
      !window.confirm(
        `Install ${countLabel} on ${dev.name}?\n\nUpdates run silently in the background. Apps being updated may briefly restart. You can freely switch tabs while this runs.`
      )
    ) {
      return;
    }
    setInstallingIds((p) => ({ ...p, [dev.device_id]: true }));
    try {
      const result = await api.installDevicePatches(dev.device_id, packages, includeOs);
      setLastInstallOutput({ deviceName: dev.name, result });
      setSelectedPkgs((prev) => ({ ...prev, [dev.device_id]: [] }));
      onToast(`${dev.name}: ${result.summary}`);
      window.setTimeout(() => void loadPatchCaches(), 2500);
    } catch (err) {
      onToast(err instanceof Error ? err.message : `Install failed on ${dev.name}`);
    } finally {
      setInstallingIds((p) => ({ ...p, [dev.device_id]: false }));
    }
  };

  const handleServiceAction = async (
    svc: ServiceInfo,
    action: 'start' | 'stop' | 'restart'
  ) => {
    if (!svcDeviceId) return;
    if (
      action === 'stop' &&
      !window.confirm(`Stop service "${svc.display_name || svc.name}"?`)
    ) {
      return;
    }
    setSvcBusyName(svc.name);
    try {
      const res = await api.controlDeviceService(svcDeviceId, svc.name, action);
      onToast(res.message || `${action} ${svc.name} succeeded`);
      await loadServicesFor(svcDeviceId);
    } catch (err) {
      onToast(err instanceof Error ? err.message : `Failed to ${action} ${svc.name}`);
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
      setQuickRunMode(false);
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

  const activeScript = useMemo(
    () => scripts.find((s) => s.id === selectedScriptId) || null,
    [scripts, selectedScriptId]
  );

  const matchingOnlineForActiveScript = useMemo(() => {
    const sh = quickRunMode ? quickShell : activeScript?.shell || 'auto';
    const tgt = quickRunMode ? 'all' : activeScript?.os_target || 'all';
    return onlinePermanent.filter((d) => scriptMatchesDevice(sh, tgt, d));
  }, [onlinePermanent, quickRunMode, quickShell, activeScript]);

  const resolveScriptTargets = (): DeviceSummary[] => {
    if (scriptTarget === 'matching_online') return matchingOnlineForActiveScript;
    if (scriptTarget === 'all_online') return onlinePermanent;
    if (scriptTarget.startsWith('group:')) {
      const g = scriptTarget.slice('group:'.length);
      return onlinePermanent.filter((d) => (d.group || '').trim() === g);
    }
    const found = onlinePermanent.find((d) => d.device_id === scriptTarget);
    return found ? [found] : [];
  };

  const handleRunScript = async () => {
    const targets = resolveScriptTargets();
    if (targets.length === 0) {
      onToast('No online computers match the selected target');
      return;
    }

    if (quickRunMode) {
      if (!quickBody.trim()) {
        onToast('Enter a command or script to run');
        return;
      }
      setScriptRunning(true);
      setScriptResults([]);
      try {
        const outcomes = await Promise.all(
          targets.map(async (dev) => {
            try {
              const res = await api.runDeviceScript(dev.device_id, {
                shell: quickShell,
                script: quickBody,
              });
              return {
                device_id: dev.device_id,
                device_name: dev.name,
                ok: res.ok,
                message: res.ok ? `Exit 0 (${res.duration_ms}ms)` : `Exit ${res.exit_code}`,
                result: res,
              };
            } catch (err) {
              return {
                device_id: dev.device_id,
                device_name: dev.name,
                ok: false,
                message: err instanceof Error ? err.message : 'Execution failed',
              };
            }
          })
        );
        setScriptResults(outcomes);
        onToast(`Quick command finished on ${targets.length} computer(s)`);
      } finally {
        setScriptRunning(false);
      }
      return;
    }

    if (!activeScript) {
      onToast('Select a saved script first');
      return;
    }
    setScriptRunning(true);
    setScriptResults([]);
    try {
      if (targets.length === 1) {
        const res = await api.runDeviceScript(targets[0].device_id, { script_id: activeScript.id });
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
          activeScript.id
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
      onToast(`Finished "${activeScript.name}" on ${targets.length} computer(s)`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Script execution failed');
    } finally {
      setScriptRunning(false);
    }
  };

  // --- Computed Fleet Health KPIs ---
  const totalPendingPatches = Object.values(patchCaches).reduce(
    (sum, c) => sum + (c.pending_count || 0),
    0
  );
  const totalSecurityPatches = Object.values(patchCaches).reduce(
    (sum, c) => sum + (c.security_count || 0),
    0
  );
  const upToDateCount = permanentDevices.filter((d) => {
    const c = patchCaches[d.device_id];
    return c && c.pending_count === 0;
  }).length;
  const rebootNeededCount = permanentDevices.filter(
    (d) => patchCaches[d.device_id]?.reboot_required
  ).length;

  const visiblePatchDevices = useMemo(() => {
    const q = patchDeviceSearch.trim().toLowerCase();
    return permanentDevices.filter((d) => {
      const c = patchCaches[d.device_id];
      if (patchCardFilter === 'pending' && !(c && c.pending_count > 0)) return false;
      if (patchCardFilter === 'up_to_date' && !(c && c.pending_count === 0)) return false;
      if (patchCardFilter === 'reboot' && !c?.reboot_required) return false;
      if (q) {
        return (
          d.name.toLowerCase().includes(q) ||
          (d.group || '').toLowerCase().includes(q) ||
          d.os.toLowerCase().includes(q)
        );
      }
      return true;
    });
  }, [permanentDevices, patchCaches, patchCardFilter, patchDeviceSearch]);

  const runningServicesCount = useMemo(
    () => services.filter((s) => s.status.toLowerCase().startsWith('running')).length,
    [services]
  );
  const stoppedServicesCount = services.length - runningServicesCount;

  const filteredServices = useMemo(() => {
    const q = svcFilter.trim().toLowerCase();
    return services.filter((s) => {
      const isRun = s.status.toLowerCase().startsWith('running');
      if (svcStatusFilter === 'running' && !isRun) return false;
      if (svcStatusFilter === 'stopped' && isRun) return false;
      if (!q) return true;
      return (
        s.name.toLowerCase().includes(q) ||
        s.display_name.toLowerCase().includes(q) ||
        s.status.toLowerCase().includes(q)
      );
    });
  }, [services, svcFilter, svcStatusFilter]);

  const anyBusyCount =
    Object.values(scanningIds).filter(Boolean).length +
    Object.values(installingIds).filter(Boolean).length +
    (scriptRunning ? 1 : 0);

  return (
    <div className="space-y-4">
      {/* Top Header + Sub-Tab Switcher */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="flex items-center gap-2">
            <h1 className="text-base font-semibold">Patches &amp; RMM</h1>
            {anyBusyCount > 0 && (
              <span className="inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full bg-sky-500/15 text-sky-400 border border-sky-500/30 text-[11px] font-medium">
                <Loader2 className="w-3 h-3 animate-spin" />
                {anyBusyCount} active task{anyBusyCount > 1 ? 's' : ''} (safe to switch tabs)
              </span>
            )}
          </div>
          <p className="text-xs text-[var(--k-text-muted)]">
            Keep Windows, macOS &amp; Linux computers updated, restart stuck services, and run fleet scripts — tasks keep running even when you switch tabs.
          </p>
        </div>
        <div className="inline-flex items-center gap-1 p-1 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)]">
          {(
            [
              ['patches', 'Updates & Patches', PackageCheck, totalPendingPatches > 0 ? totalPendingPatches : null],
              ['services', 'Services', Cog, null],
              ['scripts', 'Scripts & Commands', FileCode2, null],
            ] as const
          ).map(([id, label, Icon, badge]) => (
            <button
              key={id}
              onClick={() => setSubTab(id)}
              className={`px-3 py-1.5 rounded-lg text-xs font-medium inline-flex items-center gap-1.5 transition-colors ${
                subTab === id
                  ? 'bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)]'
                  : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
              }`}
            >
              <Icon className="w-3.5 h-3.5" />
              {label}
              {badge !== null && (
                <span
                  className={`text-[10px] font-mono px-1.5 py-0.2 rounded-full ${
                    subTab === id
                      ? 'bg-black/20 text-current'
                      : 'bg-amber-500/20 text-amber-400'
                  }`}
                >
                  {badge}
                </span>
              )}
            </button>
          ))}
        </div>
      </div>

      {/* ---------------- UPDATES & PATCHES ---------------- */}
      {subTab === 'patches' && (
        <div className="space-y-4">
          {/* 4 Clickable Fleet Health KPI Cards */}
          <div className="grid grid-cols-2 lg:grid-cols-4 gap-3">
            <button
              type="button"
              onClick={() => setPatchCardFilter('all')}
              className={`text-left p-3.5 rounded-xl bg-[var(--k-surface)] border transition ${
                patchCardFilter === 'all'
                  ? 'border-[var(--k-text-muted)] ring-1 ring-[var(--k-text-muted)]/30'
                  : 'border-[var(--k-border)] hover:border-[var(--k-text-subtle)]'
              }`}
            >
              <div className="text-[11px] text-[var(--k-text-muted)] flex items-center justify-between">
                <span>Computers Online</span>
                <span className="w-2 h-2 rounded-full bg-emerald-500" />
              </div>
              <div className="text-xl font-semibold font-mono mt-1 tabular-nums">
                {onlinePermanent.length}
                <span className="text-xs font-normal text-[var(--k-text-muted)]">
                  {' '}
                  / {permanentDevices.length}
                </span>
              </div>
            </button>

            <button
              type="button"
              onClick={() =>
                setPatchCardFilter((f) => (f === 'pending' ? 'all' : 'pending'))
              }
              className={`text-left p-3.5 rounded-xl bg-[var(--k-surface)] border transition ${
                patchCardFilter === 'pending'
                  ? 'border-amber-500/60 ring-1 ring-amber-500/30'
                  : 'border-[var(--k-border)] hover:border-amber-500/40'
              }`}
            >
              <div className="text-[11px] text-[var(--k-text-muted)] flex items-center justify-between">
                <span>Pending Updates</span>
                {totalSecurityPatches > 0 && (
                  <span className="text-[10px] px-1.5 py-0.5 rounded bg-red-500/15 text-red-400 font-medium">
                    {totalSecurityPatches} security
                  </span>
                )}
              </div>
              <div
                className={`text-xl font-semibold font-mono mt-1 tabular-nums ${
                  totalPendingPatches > 0 ? 'text-amber-400' : 'text-emerald-400'
                }`}
              >
                {totalPendingPatches}
              </div>
            </button>

            <button
              type="button"
              onClick={() =>
                setPatchCardFilter((f) => (f === 'up_to_date' ? 'all' : 'up_to_date'))
              }
              className={`text-left p-3.5 rounded-xl bg-[var(--k-surface)] border transition ${
                patchCardFilter === 'up_to_date'
                  ? 'border-emerald-500/60 ring-1 ring-emerald-500/30'
                  : 'border-[var(--k-border)] hover:border-emerald-500/40'
              }`}
            >
              <div className="text-[11px] text-[var(--k-text-muted)]">Up to Date</div>
              <div className="text-xl font-semibold font-mono mt-1 text-emerald-400 tabular-nums">
                {upToDateCount}
              </div>
            </button>

            <button
              type="button"
              onClick={() =>
                setPatchCardFilter((f) => (f === 'reboot' ? 'all' : 'reboot'))
              }
              className={`text-left p-3.5 rounded-xl bg-[var(--k-surface)] border transition ${
                patchCardFilter === 'reboot'
                  ? 'border-amber-500/60 ring-1 ring-amber-500/30'
                  : 'border-[var(--k-border)] hover:border-amber-500/40'
              }`}
            >
              <div className="text-[11px] text-[var(--k-text-muted)] flex items-center justify-between">
                <span>Reboot Pending</span>
                {rebootNeededCount > 0 && <AlertTriangle className="w-3.5 h-3.5 text-amber-400" />}
              </div>
              <div
                className={`text-xl font-semibold font-mono mt-1 tabular-nums ${
                  rebootNeededCount > 0 ? 'text-amber-400' : 'text-[var(--k-text-muted)]'
                }`}
              >
                {rebootNeededCount}
              </div>
            </button>
          </div>

          {/* Search & Scan All Bar */}
          <div className="flex flex-wrap items-center justify-between gap-2.5">
            <div className="flex items-center gap-2 flex-1 min-w-[220px] max-w-md">
              <div className="relative flex-1">
                <Search className="w-3.5 h-3.5 text-[var(--k-text-muted)] absolute left-3 top-1/2 -translate-y-1/2" />
                <input
                  value={patchDeviceSearch}
                  onChange={(e) => setPatchDeviceSearch(e.target.value)}
                  placeholder="Filter computers by name, group, or OS…"
                  className="w-full pl-8 pr-3 py-1.5 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs"
                />
              </div>
              {patchCardFilter !== 'all' && (
                <button
                  onClick={() => setPatchCardFilter('all')}
                  className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[11px] text-[var(--k-text-muted)] hover:text-[var(--k-text)] whitespace-nowrap"
                >
                  Clear filter
                </button>
              )}
            </div>

            <button
              onClick={handleScanAllOnline}
              disabled={onlinePermanent.length === 0 || Object.values(scanningIds).some(Boolean)}
              className="px-3.5 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] disabled:opacity-50 text-[var(--k-accent-fg)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              <RefreshCw
                className={`w-3.5 h-3.5 ${Object.values(scanningIds).some(Boolean) ? 'animate-spin' : ''}`}
              />
              {Object.values(scanningIds).some(Boolean)
                ? 'Scanning Fleet…'
                : `Scan All Online (${onlinePermanent.length})`}
            </button>
          </div>

          {/* Last Patch Install Log Card */}
          {lastInstallOutput && (
            <div className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-2">
              <div className="flex items-center justify-between gap-2">
                <div className="text-xs font-semibold flex items-center gap-1.5">
                  <Terminal className="w-3.5 h-3.5 text-emerald-400 shrink-0" />
                  <span>
                    {lastInstallOutput.deviceName} — {lastInstallOutput.result.summary}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  {lastInstallOutput.result.output && (
                    <button
                      onClick={() =>
                        void copyWithBadge('patch_out', lastInstallOutput.result.output)
                      }
                      className="px-2 py-1 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[11px] inline-flex items-center gap-1"
                    >
                      {copiedId === 'patch_out' ? (
                        <Check className="w-3 h-3 text-emerald-400" />
                      ) : (
                        <Copy className="w-3 h-3" />
                      )}
                      {copiedId === 'patch_out' ? 'Copied' : 'Copy Log'}
                    </button>
                  )}
                  <button
                    onClick={() => setLastInstallOutput(null)}
                    className="text-[11px] text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                  >
                    Dismiss
                  </button>
                </div>
              </div>
              {lastInstallOutput.result.output && (
                <pre className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-[11px] font-mono max-h-48 overflow-auto whitespace-pre-wrap">
                  {lastInstallOutput.result.output}
                </pre>
              )}
            </div>
          )}

          {/* Computer Patch List */}
          <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] overflow-hidden">
            {visiblePatchDevices.length === 0 ? (
              <div className="p-8 text-center text-xs text-[var(--k-text-muted)] space-y-2">
                <PackageCheck className="w-7 h-7 mx-auto opacity-50" />
                <div>
                  {permanentDevices.length === 0
                    ? 'No enrolled Host Agents yet. Install Kestrel Host Agent to manage updates here.'
                    : 'No computers match this filter.'}
                </div>
              </div>
            ) : (
              <div className="divide-y divide-[var(--k-border)]">
                {visiblePatchDevices.map((dev) => {
                  const cache = patchCaches[dev.device_id];
                  const isScanning = Boolean(scanningIds[dev.device_id]);
                  const isInstalling = Boolean(installingIds[dev.device_id]);
                  const isOpen = expandedPatchDev === dev.device_id;
                  const updates = cache?.report?.updates || [];
                  const pkgQuery = (pkgFilterByDev[dev.device_id] || '').trim().toLowerCase();
                  const filteredUpdates = pkgQuery
                    ? updates.filter(
                        (u) =>
                          u.name.toLowerCase().includes(pkgQuery) ||
                          u.id.toLowerCase().includes(pkgQuery) ||
                          u.source.toLowerCase().includes(pkgQuery)
                      )
                    : updates;
                  const chosen = selectedPkgs[dev.device_id] || [];
                  const hasKnownZeroUpdates = Boolean(cache && cache.pending_count === 0);

                  return (
                    <div key={dev.device_id} className="p-3.5 space-y-3">
                      <div className="flex flex-wrap items-center justify-between gap-3">
                        <div
                          onClick={() => setExpandedPatchDev(isOpen ? null : dev.device_id)}
                          className="flex items-center gap-2.5 min-w-0 flex-1 cursor-pointer select-none group"
                        >
                          <span className="p-1 rounded text-[var(--k-text-muted)] group-hover:bg-[var(--k-surface-2)]">
                            {isOpen ? (
                              <ChevronDown className="w-4 h-4" />
                            ) : (
                              <ChevronRight className="w-4 h-4" />
                            )}
                          </span>
                          <div className="w-8 h-8 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex items-center justify-center relative shrink-0">
                            <OsIcon os={dev.os} className="w-4 h-4 text-[var(--k-text-muted)]" />
                            <span
                              className={`w-2 h-2 rounded-full absolute -top-0.5 -right-0.5 ring-2 ring-[var(--k-surface)] ${
                                dev.online ? 'bg-emerald-500' : 'bg-zinc-600'
                              }`}
                            />
                          </div>
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-1.5">
                              <span className="text-sm font-semibold truncate">{dev.name}</span>
                              {dev.group && (
                                <span className="text-[10px] px-1.5 py-0.5 rounded bg-sky-500/10 text-sky-400 border border-sky-500/20">
                                  {dev.group}
                                </span>
                              )}
                              {isScanning && (
                                <span className="text-[10px] px-1.5 py-0.5 rounded bg-sky-500/15 text-sky-300 border border-sky-500/30 inline-flex items-center gap-1">
                                  <Loader2 className="w-2.5 h-2.5 animate-spin" /> Scanning…
                                </span>
                              )}
                              {isInstalling && (
                                <span className="text-[10px] px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-300 border border-emerald-500/30 inline-flex items-center gap-1">
                                  <Loader2 className="w-2.5 h-2.5 animate-spin" /> Installing…
                                </span>
                              )}
                            </div>
                            <div
                              className="text-[11px] text-[var(--k-text-muted)]"
                              title={cache ? new Date(cache.checked_at).toLocaleString() : undefined}
                            >
                              {cache
                                ? `${cache.report?.package_manager || 'Packages'} • Checked ${formatRelativeTime(cache.checked_at)}`
                                : dev.online
                                ? 'Not scanned yet — click Scan to check for updates'
                                : 'Offline'}
                            </div>
                          </div>
                        </div>

                        <div className="flex flex-wrap items-center gap-1.5">
                          {cache ? (
                            cache.pending_count === 0 ? (
                              <span className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-emerald-500/10 text-emerald-400 border border-emerald-500/20 text-[11px] font-medium">
                                <CheckCircle2 className="w-3.5 h-3.5" /> Up to date
                              </span>
                            ) : (
                              <button
                                onClick={() => setExpandedPatchDev(isOpen ? null : dev.device_id)}
                                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-amber-500/15 hover:bg-amber-500/25 text-amber-300 border border-amber-500/30 text-[11px] font-medium"
                              >
                                {cache.pending_count} update{cache.pending_count === 1 ? '' : 's'}
                                {cache.security_count > 0 && (
                                  <span className="text-red-400 font-semibold">
                                    • {cache.security_count} security
                                  </span>
                                )}
                              </button>
                            )
                          ) : null}

                          {cache?.reboot_required && dev.online && (
                            <button
                              onClick={() => onRebootDevice(dev)}
                              className="px-2.5 py-1 rounded-lg bg-amber-500/15 hover:bg-amber-500/25 text-amber-300 border border-amber-500/30 text-[11px] font-medium inline-flex items-center gap-1"
                            >
                              <RotateCw className="w-3 h-3" /> Reboot Now
                            </button>
                          )}

                          <button
                            onClick={() => handleScanDevice(dev)}
                            disabled={!dev.online || isScanning}
                            className="px-2.5 py-1 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] disabled:opacity-40 border border-[var(--k-border)] text-[11px] font-medium inline-flex items-center gap-1"
                          >
                            <RefreshCw className={`w-3 h-3 ${isScanning ? 'animate-spin' : ''}`} />
                            Scan
                          </button>

                          {!hasKnownZeroUpdates && (
                            <button
                              onClick={() => handleInstallPatches(dev, [], true)}
                              disabled={!dev.online || isInstalling}
                              className="px-2.5 py-1 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] disabled:opacity-40 text-[var(--k-accent-fg)] text-[11px] font-medium inline-flex items-center gap-1"
                            >
                              <Download className="w-3 h-3" />
                              {isInstalling ? 'Installing…' : 'Install All'}
                            </button>
                          )}
                        </div>
                      </div>

                      {isOpen && (
                        <div className="pl-2 md:pl-10 space-y-2.5 pt-1 border-t border-[var(--k-border)]/60">
                          {/* Per-Computer Quick Shortcuts */}
                          {dev.online && (
                            <div className="flex flex-wrap items-center justify-between gap-2">
                              <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                                <button
                                  onClick={() => onConnectDevice(dev)}
                                  className="px-2.5 py-1 rounded-md bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] inline-flex items-center gap-1"
                                >
                                  <MonitorPlay className="w-3 h-3" /> Remote Desktop
                                </button>
                                <button
                                  onClick={() => {
                                    setSvcDeviceId(dev.device_id);
                                    setSubTab('services');
                                  }}
                                  className="px-2.5 py-1 rounded-md bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] inline-flex items-center gap-1"
                                >
                                  <Cog className="w-3 h-3" /> Services
                                </button>
                                <button
                                  onClick={() => {
                                    setScriptTarget(dev.device_id);
                                    setSubTab('scripts');
                                  }}
                                  className="px-2.5 py-1 rounded-md bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] inline-flex items-center gap-1"
                                >
                                  <Terminal className="w-3 h-3" /> Run Script
                                </button>
                                <button
                                  onClick={() => onRebootDevice(dev)}
                                  className="px-2.5 py-1 rounded-md bg-[var(--k-bg)] hover:bg-amber-500/10 hover:text-amber-300 border border-[var(--k-border)] inline-flex items-center gap-1"
                                >
                                  <RotateCw className="w-3 h-3" /> Reboot
                                </button>
                              </div>
                            </div>
                          )}

                          {cache?.report?.note && (
                            <div className="text-[11px] text-[var(--k-text-muted)]">
                              Note: {cache.report.note}
                            </div>
                          )}

                          {updates.length === 0 ? (
                            <div className="text-xs text-[var(--k-text-muted)] py-1.5">
                              {cache
                                ? 'No pending updates found on this computer.'
                                : 'Click Scan above to check for Windows, macOS, or Linux updates.'}
                            </div>
                          ) : (
                            <>
                              {/* Package Toolbar: Search + Select All / Security Only / Install Selected */}
                              <div className="flex flex-wrap items-center justify-between gap-2">
                                <div className="flex flex-wrap items-center gap-1.5 flex-1 min-w-[200px]">
                                  <input
                                    value={pkgFilterByDev[dev.device_id] || ''}
                                    onChange={(e) =>
                                      setPkgFilterByDev((p) => ({
                                        ...p,
                                        [dev.device_id]: e.target.value,
                                      }))
                                    }
                                    placeholder={`Search ${updates.length} updates…`}
                                    className="px-2.5 py-1 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] text-xs w-48"
                                  />
                                  <button
                                    onClick={() =>
                                      setSelectedPkgs((p) => ({
                                        ...p,
                                        [dev.device_id]: filteredUpdates.map((u) => u.id),
                                      }))
                                    }
                                    className="px-2 py-1 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[11px]"
                                  >
                                    Select All
                                  </button>
                                  {updates.some((u) => u.is_security) && (
                                    <button
                                      onClick={() =>
                                        setSelectedPkgs((p) => ({
                                          ...p,
                                          [dev.device_id]: updates
                                            .filter((u) => u.is_security)
                                            .map((u) => u.id),
                                        }))
                                      }
                                      className="px-2 py-1 rounded-md bg-red-500/10 text-red-400 border border-red-500/25 text-[11px]"
                                    >
                                      Security Only
                                    </button>
                                  )}
                                  {chosen.length > 0 && (
                                    <button
                                      onClick={() =>
                                        setSelectedPkgs((p) => ({ ...p, [dev.device_id]: [] }))
                                      }
                                      className="px-2 py-1 text-[11px] text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                                    >
                                      Clear ({chosen.length})
                                    </button>
                                  )}
                                </div>
                                {chosen.length > 0 && (
                                  <button
                                    onClick={() => handleInstallPatches(dev, chosen, false)}
                                    disabled={!dev.online || isInstalling}
                                    className="px-3 py-1 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 text-white text-xs font-medium inline-flex items-center gap-1.5"
                                  >
                                    <Download className="w-3.5 h-3.5" />
                                    Install Selected ({chosen.length})
                                  </button>
                                )}
                              </div>

                              <div className="max-h-60 overflow-y-auto rounded-lg border border-[var(--k-border)] bg-[var(--k-bg)] divide-y divide-[var(--k-border)]">
                                {filteredUpdates.map((u) => {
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
          {/* Quick Computer Pill Switcher */}
          {onlinePermanent.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              {onlinePermanent.map((d) => (
                <button
                  key={d.device_id}
                  onClick={() => setSvcDeviceId(d.device_id)}
                  className={`px-3 py-1.5 rounded-lg border text-xs font-medium inline-flex items-center gap-1.5 transition ${
                    svcDeviceId === d.device_id
                      ? 'bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)] border-transparent'
                      : 'bg-[var(--k-surface)] border-[var(--k-border)] text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                  }`}
                >
                  <OsIcon os={d.os} className="w-3.5 h-3.5" />
                  {d.name}
                </button>
              ))}
            </div>
          )}

          {/* Search + Status Filter Pills */}
          <div className="flex flex-wrap items-center gap-2.5 p-3 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)]">
            <div className="relative flex-1 min-w-[200px]">
              <Search className="w-3.5 h-3.5 text-[var(--k-text-muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
              <input
                value={svcFilter}
                onChange={(e) => setSvcFilter(e.target.value)}
                placeholder="Search services (e.g. Spooler, Docker, Audio, SSH)…"
                className="w-full pl-8 pr-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
              />
            </div>

            <div className="inline-flex items-center gap-0.5 p-0.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs">
              {(
                [
                  ['all', `All (${services.length})`],
                  ['running', `Running (${runningServicesCount})`],
                  ['stopped', `Stopped (${stoppedServicesCount})`],
                ] as const
              ).map(([id, label]) => (
                <button
                  key={id}
                  onClick={() => setSvcStatusFilter(id)}
                  className={`px-2.5 py-1 rounded-md transition ${
                    svcStatusFilter === id
                      ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] font-medium'
                      : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                  }`}
                >
                  {label}
                </button>
              ))}
            </div>

            <button
              onClick={() => void loadServicesFor(svcDeviceId)}
              disabled={!svcDeviceId || svcLoading}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
            >
              <RefreshCw className={`w-3.5 h-3.5 ${svcLoading ? 'animate-spin' : ''}`} />
              Refresh
            </button>
          </div>

          <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] overflow-hidden">
            {svcLoading ? (
              <div className="p-8 text-center text-xs text-[var(--k-text-muted)] inline-flex items-center justify-center gap-2 w-full">
                <Loader2 className="w-4 h-4 animate-spin" /> Loading services…
              </div>
            ) : filteredServices.length === 0 ? (
              <div className="p-8 text-center text-xs text-[var(--k-text-muted)]">
                {onlinePermanent.length === 0
                  ? 'No online computers available.'
                  : 'No services match your filter.'}
              </div>
            ) : (
              <div className="max-h-[540px] overflow-y-auto divide-y divide-[var(--k-border)]">
                {filteredServices.map((svc) => {
                  const isRunning = svc.status.toLowerCase().startsWith('running');
                  const busy = svcBusyName === svc.name;
                  const protectedSvc = isProtectedService(svc.name);
                  return (
                    <div
                      key={svc.name}
                      className="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-3 text-xs hover:bg-[var(--k-surface-2)]/50"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="font-medium truncate">{svc.display_name || svc.name}</div>
                        <div className="text-[11px] font-mono text-[var(--k-text-muted)] truncate">
                          {svc.name} • {svc.start_type}
                        </div>
                      </div>
                      <div className="flex items-center gap-1.5 shrink-0">
                        <span
                          className={`px-2 py-0.5 rounded-md text-[10px] font-medium border ${
                            isRunning
                              ? 'bg-emerald-500/10 text-emerald-400 border-emerald-500/20'
                              : 'bg-[var(--k-surface-2)] text-[var(--k-text-muted)] border-[var(--k-border)]'
                          }`}
                        >
                          {svc.status}
                        </span>
                        {protectedSvc ? (
                          <span
                            title="Protected to prevent remote lockout"
                            className="inline-flex items-center gap-1 px-2 py-1 rounded-md bg-sky-500/10 text-sky-400 border border-sky-500/20 text-[10px] font-medium"
                          >
                            <Shield className="w-3 h-3" /> Protected
                          </span>
                        ) : !isRunning ? (
                          <button
                            onClick={() => handleServiceAction(svc, 'start')}
                            disabled={busy}
                            className="px-2.5 py-1 rounded-md bg-emerald-500/10 hover:bg-emerald-500/20 text-emerald-400 border border-emerald-500/25 disabled:opacity-40 text-[11px] font-medium inline-flex items-center gap-1"
                          >
                            <Play className="w-3 h-3" /> Start
                          </button>
                        ) : (
                          <>
                            <button
                              onClick={() => handleServiceAction(svc, 'restart')}
                              disabled={busy}
                              className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] disabled:opacity-40 text-[11px] font-medium inline-flex items-center gap-1"
                            >
                              <RotateCw className={`w-3 h-3 ${busy ? 'animate-spin' : ''}`} />
                              Restart
                            </button>
                            <button
                              onClick={() => handleServiceAction(svc, 'stop')}
                              disabled={busy}
                              className="px-2.5 py-1 rounded-md bg-red-500/10 hover:bg-red-500/20 text-red-400 border border-red-500/25 disabled:opacity-40 text-[11px] font-medium inline-flex items-center gap-1"
                            >
                              <Square className="w-3 h-3" /> Stop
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

      {/* ---------------- SCRIPTS & COMMANDS ---------------- */}
      {subTab === 'scripts' && (
        <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
          <div className="lg:col-span-4 space-y-2.5">
            <div className="flex items-center justify-between gap-1.5">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-[var(--k-text-muted)]">
                Script Library ({scripts.length})
              </h2>
              <div className="flex items-center gap-1.5">
                <button
                  onClick={() => {
                    setEditingScript(null);
                    setQuickRunMode(true);
                  }}
                  className={`px-2.5 py-1 rounded-md border text-[11px] font-medium inline-flex items-center gap-1 ${
                    quickRunMode
                      ? 'bg-emerald-600 text-white border-transparent'
                      : 'bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border-[var(--k-border)]'
                  }`}
                >
                  <Zap className="w-3 h-3" /> Quick Run
                </button>
                <button
                  onClick={() => {
                    setQuickRunMode(false);
                    setEditingScript({
                      name: '',
                      description: '',
                      shell: 'powershell',
                      os_target: 'windows',
                      body: '',
                    });
                  }}
                  className="px-2.5 py-1 rounded-md bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] text-[11px] font-medium inline-flex items-center gap-1"
                >
                  <Plus className="w-3 h-3" /> New
                </button>
              </div>
            </div>

            <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] divide-y divide-[var(--k-border)] overflow-hidden">
              {scripts.map((s) => (
                <div
                  key={s.id}
                  onClick={() => {
                    setSelectedScriptId(s.id);
                    setEditingScript(null);
                    setQuickRunMode(false);
                  }}
                  className={`p-3 cursor-pointer transition-colors ${
                    !quickRunMode && selectedScriptId === s.id
                      ? 'bg-[var(--k-surface-2)]'
                      : 'hover:bg-[var(--k-surface-2)]/50'
                  }`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="text-xs font-medium truncate">{s.name}</div>
                    <span className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-bg)] border border-[var(--k-border)] text-[var(--k-text-muted)] shrink-0">
                      {osTargetLabel(s.shell, s.os_target)}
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
                    onChange={(e) => {
                      const sh = e.target.value;
                      const os_target =
                        sh === 'powershell' || sh === 'cmd'
                          ? 'windows'
                          : sh === 'bash' || sh === 'sh'
                          ? 'unix'
                          : 'all';
                      setEditingScript({ ...editingScript, shell: sh, os_target });
                    }}
                    className="px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  >
                    <option value="powershell">PowerShell (Windows)</option>
                    <option value="cmd">CMD (Windows)</option>
                    <option value="bash">Bash (macOS / Linux)</option>
                    <option value="sh">POSIX sh (macOS / Linux)</option>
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
                  placeholder="Write PowerShell or Bash commands…"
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
            ) : quickRunMode ? (
              <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-sm font-semibold flex items-center gap-1.5">
                      <Zap className="w-4 h-4 text-emerald-400" /> Quick One-Off Command
                    </div>
                    <div className="text-xs text-[var(--k-text-muted)]">
                      Run a quick command across 1 computer, a group, or all matching machines without saving it.
                    </div>
                  </div>
                  <select
                    value={quickShell}
                    onChange={(e) => setQuickShell(e.target.value)}
                    className="px-2.5 py-1 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  >
                    <option value="auto">Auto (OS Default)</option>
                    <option value="powershell">PowerShell (Windows)</option>
                    <option value="cmd">CMD (Windows)</option>
                    <option value="bash">Bash (macOS / Linux)</option>
                  </select>
                </div>
                <textarea
                  rows={5}
                  value={quickBody}
                  onChange={(e) => setQuickBody(e.target.value)}
                  placeholder="e.g. hostname; whoami  (or Get-Uptime / df -h)"
                  className="w-full p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs"
                />
                <div className="flex flex-wrap items-center gap-2">
                  <select
                    value={scriptTarget}
                    onChange={(e) => setScriptTarget(e.target.value)}
                    className="flex-1 min-w-[200px] px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  >
                    <option value="matching_online">
                      Matching OS Online ({matchingOnlineForActiveScript.length})
                    </option>
                    <option value="all_online">
                      All Online Computers ({onlinePermanent.length})
                    </option>
                    {groups.map((g) => (
                      <option key={g} value={`group:${g}`}>
                        Group: {g}
                      </option>
                    ))}
                    {onlinePermanent.map((d) => (
                      <option key={d.device_id} value={d.device_id}>
                        Computer: {d.name} ({d.os})
                      </option>
                    ))}
                  </select>
                  <button
                    onClick={() => void handleRunScript()}
                    disabled={scriptRunning || onlinePermanent.length === 0 || !quickBody.trim()}
                    className="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 text-white text-xs font-medium inline-flex items-center gap-1.5"
                  >
                    {scriptRunning ? (
                      <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    ) : (
                      <Play className="w-3.5 h-3.5" />
                    )}
                    {scriptRunning ? 'Running…' : 'Run Now'}
                  </button>
                </div>
              </div>
            ) : !activeScript ? (
              <div className="p-8 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] text-center text-xs text-[var(--k-text-muted)]">
                Select a script on the left, click <strong>Quick Run</strong>, or create a new script.
              </div>
            ) : (
              <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="flex items-center gap-2">
                      <span className="text-sm font-semibold">{activeScript.name}</span>
                      <span className="text-[10px] font-mono px-1.5 py-0.5 rounded bg-[var(--k-bg)] border border-[var(--k-border)] text-[var(--k-text-muted)]">
                        {activeScript.shell} • {osTargetLabel(activeScript.shell, activeScript.os_target)}
                      </span>
                    </div>
                    <div className="text-xs text-[var(--k-text-muted)] mt-0.5">
                      {activeScript.description}
                    </div>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <button
                      onClick={() => setEditingScript({ ...activeScript })}
                      className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-[11px]"
                    >
                      Edit
                    </button>
                    <button
                      onClick={() => handleDeleteScript(activeScript)}
                      className="p-1.5 rounded-md bg-red-500/10 hover:bg-red-500/20 text-red-400 border border-red-500/20"
                      title="Delete script"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  </div>
                </div>

                <pre className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-[11px] max-h-48 overflow-auto whitespace-pre-wrap">
                  {activeScript.body}
                </pre>

                <div className="flex flex-wrap items-center gap-2 pt-1">
                  <select
                    value={scriptTarget}
                    onChange={(e) => setScriptTarget(e.target.value)}
                    className="flex-1 min-w-[200px] px-3 py-1.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
                  >
                    <option value="matching_online">
                      Matching OS Online ({matchingOnlineForActiveScript.length}{' '}
                      {osTargetLabel(activeScript.shell, activeScript.os_target)})
                    </option>
                    <option value="all_online">
                      All Online Computers ({onlinePermanent.length})
                    </option>
                    {groups.map((g) => (
                      <option key={g} value={`group:${g}`}>
                        Group: {g}
                      </option>
                    ))}
                    {onlinePermanent.map((d) => (
                      <option key={d.device_id} value={d.device_id}>
                        Computer: {d.name} ({d.os})
                      </option>
                    ))}
                  </select>
                  <button
                    onClick={() => void handleRunScript()}
                    disabled={scriptRunning || onlinePermanent.length === 0}
                    className="px-4 py-1.5 rounded-lg bg-emerald-600 hover:bg-emerald-500 disabled:opacity-40 text-white text-xs font-medium inline-flex items-center gap-1.5"
                  >
                    {scriptRunning ? (
                      <Loader2 className="w-3.5 h-3.5 animate-spin" />
                    ) : (
                      <Play className="w-3.5 h-3.5" />
                    )}
                    {scriptRunning ? 'Running…' : 'Run Script'}
                  </button>
                </div>
              </div>
            )}

            {/* Live Script Output Cards */}
            {scriptResults.length > 0 && (
              <div className="space-y-2.5">
                {scriptResults.map((r) => {
                  const fullText = [r.result?.stdout, r.result?.stderr]
                    .filter(Boolean)
                    .join('\n--- STDERR ---\n');
                  return (
                    <div
                      key={r.device_id}
                      className="p-3.5 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-2"
                    >
                      <div className="flex items-center justify-between gap-2 text-xs">
                        <span className="font-semibold">{r.device_name}</span>
                        <div className="flex items-center gap-2">
                          {fullText && (
                            <button
                              onClick={() => void copyWithBadge(`scr_${r.device_id}`, fullText)}
                              className="px-2 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[10px] inline-flex items-center gap-1"
                            >
                              {copiedId === `scr_${r.device_id}` ? (
                                <Check className="w-3 h-3 text-emerald-400" />
                              ) : (
                                <Copy className="w-3 h-3" />
                              )}
                              {copiedId === `scr_${r.device_id}` ? 'Copied' : 'Copy'}
                            </button>
                          )}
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
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
