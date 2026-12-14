import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Monitor,
  MonitorPlay,
  MonitorOff,
  MousePointerClick,
  LifeBuoy,
  ScrollText,
  SlidersHorizontal,
  Settings,
  Download,
  Search,
  Plus,
  Terminal,
  FolderOpen,
  Clipboard,
  Volume2,
  MessageSquare,
  Trash2,
  Power,
  LogOut,
  Copy,
  Check,
  Laptop,
  Server,
  RefreshCw,
  Sun,
  Moon,
  Cpu,
  Pencil,
  KeyRound,
  Star,
  ShieldCheck,
  PanelLeftClose,
  PanelLeftOpen,
  RotateCw,
  PackageCheck,
  ArrowUpCircle,
  CheckSquare,
  FolderKanban,
  Wrench,
  Loader2,
} from 'lucide-react';
import { api, ApiError, setAuthToken } from '../lib/api';
import {
  GlobalPrivacyDefaults,
  loadGlobalPrivacyDefaults,
  saveGlobalPrivacyDefaults,
} from '../lib/devicePrefs';
import { buildAgentWsUrl, buildPublicBaseUrl, copyText } from '../lib/clipboard';
import {
  AuditLogEntry,
  Capabilities,
  DevicePatchCacheEntry,
  DeviceSummary,
  FleetPolicies,
  SupportLinkRecord,
} from '../lib/types';
import { SupportLinkModal } from './SupportLinkModal';
import { RemoteSessionView } from './RemoteSessionView';
import { SettingsPanel } from './SettingsPanel';
import { DownloadsPanel } from './DownloadsPanel';
import { RmmBackgroundStatus, RmmPanel } from './RmmPanel';

interface DashboardProps {
  username: string;
  ephemeral: boolean;
  totpEnabled: boolean;
  pangolinDetected: boolean;
  publicUrl?: string | null;
  enrollToken: string | null;
  serverVersion: string;
  theme: 'dark' | 'light';
  onToggleTheme: () => void;
  onTotpChange: (enabled: boolean) => void;
  onEnrollTokenChange: (next: string) => void;
  onLogout: () => void;
}

type NavTab = 'devices' | 'rmm' | 'quick_support' | 'downloads' | 'audit' | 'plugins' | 'settings';
type OsFilter = 'all' | 'windows' | 'macos' | 'linux' | 'online';

export const Dashboard: React.FC<DashboardProps> = ({
  username,
  ephemeral,
  totpEnabled,
  pangolinDetected,
  publicUrl,
  enrollToken,
  serverVersion,
  theme,
  onToggleTheme,
  onTotpChange,
  onEnrollTokenChange,
  onLogout,
}) => {
  const [nav, setNav] = useState<NavTab>('devices');
  const [devices, setDevices] = useState<DeviceSummary[]>([]);
  const [refreshing, setRefreshing] = useState(false);
  const [supportLinks, setSupportLinks] = useState<SupportLinkRecord[]>([]);
  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [auditQuery, setAuditQuery] = useState('');
  const [policies, setPolicies] = useState<FleetPolicies | null>(null);
  const [search, setSearch] = useState('');
  const [osFilter, setOsFilter] = useState<OsFilter>('all');
  const [groupFilter, setGroupFilter] = useState<string>('all');
  const [selectMode, setSelectMode] = useState(false);
  const [selectedDeviceIds, setSelectedDeviceIds] = useState<string[]>([]);
  const [bulkBusy, setBulkBusy] = useState(false);
  const [updatingAllAgents, setUpdatingAllAgents] = useState(false);
  const [rmmFocus, setRmmFocus] = useState<{ deviceId: string | null; nonce: number }>({
    deviceId: null,
    nonce: 0,
  });
  const [rmmPatchMap, setRmmPatchMap] = useState<Record<string, DevicePatchCacheEntry>>({});
  const [rmmStatus, setRmmStatus] = useState<RmmBackgroundStatus>({
    runningCount: 0,
    label: '',
  });
  const [showSupportModal, setShowSupportModal] = useState(false);
  const [copiedCmd, setCopiedCmd] = useState(false);
  const [sidebarCollapsed, setSidebarCollapsed] = useState<boolean>(() => {
    try {
      return localStorage.getItem('kestrel_sidebar_collapsed') === '1';
    } catch {
      return false;
    }
  });

  const toggleSidebar = () => {
    setSidebarCollapsed((prev) => {
      const next = !prev;
      try {
        localStorage.setItem('kestrel_sidebar_collapsed', next ? '1' : '0');
      } catch {
        // ignore
      }
      return next;
    });
  };

  const [activeSession, setActiveSession] = useState<{
    device: DeviceSummary;
    initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat';
    initialMonitor?: number;
    pairingCode?: string;
    backgroundOnly?: boolean;
  } | null>(null);

  const [editingMeta, setEditingMeta] = useState<{
    device: DeviceSummary;
    notes: string;
    tagsText: string;
    group: string;
    pinned: boolean;
    autoCurtain: boolean;
    autoBlockInput: boolean;
    autoLockOnDisconnect: boolean;
  } | null>(null);
  const [globalPrivacy, setGlobalPrivacy] = useState<GlobalPrivacyDefaults>(() =>
    loadGlobalPrivacyDefaults()
  );
  const [wakingDevice, setWakingDevice] = useState<{
    deviceId: string;
    name: string;
    startedAt: number;
  } | null>(null);

  const popoutConsumedRef = useRef<boolean>(false);
  const resumeConsumedRef = useRef<boolean>(false);

  // Persist active session in sessionStorage so Fold open/close or mobile tab reload never drops you back to the Dashboard
  useEffect(() => {
    try {
      if (activeSession && !activeSession.pairingCode) {
        sessionStorage.setItem(
          'kestrel_active_session_v1',
          JSON.stringify({
            deviceId: activeSession.device.device_id,
            initialTab: activeSession.initialTab,
            initialMonitor: activeSession.initialMonitor,
            backgroundOnly: Boolean(activeSession.backgroundOnly),
            savedAt: Date.now(),
          })
        );
      }
    } catch {
      // ignore storage errors
    }
  }, [activeSession]);

  useEffect(() => {
    if (popoutConsumedRef.current) return;
    const params = new URLSearchParams(window.location.search);
    const popId = params.get('popout');
    const popMon = Number(params.get('monitor') || '0');
    if (popId && !activeSession && devices.length > 0) {
      const target = devices.find((d) => d.device_id === popId && d.online);
      if (target) {
        popoutConsumedRef.current = true;
        resumeConsumedRef.current = true;
        setActiveSession({ device: target, initialMonitor: Number.isNaN(popMon) ? 0 : popMon });
      }
    }
  }, [devices, activeSession]);

  useEffect(() => {
    if (resumeConsumedRef.current || activeSession || devices.length === 0) return;
    const params = new URLSearchParams(window.location.search);
    if (params.get('popout')) return;
    try {
      const raw = sessionStorage.getItem('kestrel_active_session_v1');
      if (!raw) {
        resumeConsumedRef.current = true;
        return;
      }
      const saved = JSON.parse(raw) as {
        deviceId?: string;
        initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat';
        initialMonitor?: number;
        backgroundOnly?: boolean;
        savedAt?: number;
      };
      if (!saved.deviceId || (saved.savedAt && Date.now() - saved.savedAt > 4 * 60 * 60 * 1000)) {
        sessionStorage.removeItem('kestrel_active_session_v1');
        resumeConsumedRef.current = true;
        return;
      }
      const target = devices.find((d) => d.device_id === saved.deviceId && d.online);
      resumeConsumedRef.current = true;
      if (target && !target.pairing_code_active) {
        setActiveSession({
          device: target,
          initialTab: saved.initialTab,
          initialMonitor: saved.initialMonitor,
          backgroundOnly: saved.backgroundOnly,
        });
      }
    } catch {
      resumeConsumedRef.current = true;
    }
  }, [devices, activeSession]);

  const [pairingPrompt, setPairingPrompt] = useState<{
    device: DeviceSummary;
    initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat';
    backgroundOnly?: boolean;
  } | null>(null);
  const [pairingInput, setPairingInput] = useState('');
  const [quickJoinOpen, setQuickJoinOpen] = useState(false);
  const [quickJoinCode, setQuickJoinCode] = useState('');
  const [quickJoinDeviceId, setQuickJoinDeviceId] = useState('');
  const [toast, setToast] = useState<string | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const activeSessionRef = useRef(activeSession);
  activeSessionRef.current = activeSession;

  const showToast = (msg: string) => {
    setToast(msg);
    setTimeout(() => setToast(null), 3200);
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (activeSessionRef.current) return;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchInputRef.current?.focus();
      } else if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'b') {
        const tag = (e.target as HTMLElement | null)?.tagName;
        if (tag === 'INPUT' || tag === 'TEXTAREA') return;
        e.preventDefault();
        toggleSidebar();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  const refreshDevices = async (manual = false) => {
    if (manual) setRefreshing(true);
    try {
      const list = await api.listDevices();
      setDevices(list);
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        setAuthToken(null, true);
        onLogout();
      }
    } finally {
      if (manual) setTimeout(() => setRefreshing(false), 300);
    }
  };

  useEffect(() => {
    refreshDevices();
    api.getPolicies().then(setPolicies).catch(() => {});
    const t = window.setInterval(() => {
      if (!activeSessionRef.current && !document.hidden) {
        refreshDevices(false);
      }
    }, 4000);
    return () => clearInterval(t);
  }, []);

  // Wake & Auto-Connect polling loop (polls every 2.5s for up to 90s, connects the instant target comes online)
  useEffect(() => {
    if (!wakingDevice) return;
    const target = devices.find((d) => d.device_id === wakingDevice.deviceId);
    if (target?.online) {
      setWakingDevice(null);
      showToast(`${target.name} is awake — connecting…`);
      startConnect(target);
      return;
    }
    const timer = window.setInterval(() => {
      if (Date.now() - wakingDevice.startedAt > 90_000) {
        setWakingDevice(null);
        showToast(`${wakingDevice.name} did not come online within 90s`);
        return;
      }
      void refreshDevices(false);
    }, 2500);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wakingDevice, devices]);

  useEffect(() => {
    if (nav === 'quick_support') {
      api.listSupportLinks().then(setSupportLinks).catch(() => {});
    } else if (nav === 'audit') {
      api.listAuditLogs().then(setAuditLogs).catch(() => {});
    } else if (nav === 'plugins') {
      api.getPolicies().then(setPolicies).catch(() => {});
    }
  }, [nav]);

  // Enforce FleetPolicies.idle_lock_minutes (auto-lock vault console after N minutes of inactivity)
  useEffect(() => {
    const mins = policies?.idle_lock_minutes ?? 0;
    if (!mins || mins <= 0) return;
    let lastActivity = Date.now();
    const bump = () => {
      lastActivity = Date.now();
    };
    const events: Array<keyof WindowEventMap> = ['pointerdown', 'keydown', 'wheel', 'touchstart'];
    events.forEach((ev) => window.addEventListener(ev, bump, { passive: true }));
    const timer = window.setInterval(() => {
      if (Date.now() - lastActivity >= mins * 60_000) {
        try {
          sessionStorage.removeItem('kestrel_active_session_v1');
        } catch {
          // ignore
        }
        api.logout().catch(() => {});
        setAuthToken(null, true);
        onLogout();
      }
    }, 15_000);
    return () => {
      window.clearInterval(timer);
      events.forEach((ev) => window.removeEventListener(ev, bump));
    };
  }, [policies?.idle_lock_minutes, onLogout]);

  const deviceGroups = useMemo(() => {
    const set = new Set<string>();
    devices.forEach((d) => {
      if (d.group && d.group.trim()) set.add(d.group.trim());
    });
    return Array.from(set).sort((a, b) => a.localeCompare(b));
  }, [devices]);

  const isDeviceOutdated = (d: DeviceSummary) => {
    if (!d.online || d.access_mode !== 'permanent') return false;
    const b = (d.telemetry?.agent_build || '').trim().replace(/^v/, '');
    if (!b) return false;
    return !b.startsWith(serverVersion);
  };

  const outdatedOnlineDevices = useMemo(
    () => devices.filter((d) => isDeviceOutdated(d)),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [devices, serverVersion]
  );

  const filteredDevices = useMemo(() => {
    const list = devices.filter((d) => {
      if (osFilter === 'online' && !d.online) return false;
      if (osFilter !== 'all' && osFilter !== 'online' && d.os !== osFilter) return false;
      if (groupFilter !== 'all' && (d.group || '').trim() !== groupFilter) return false;
      if (search.trim()) {
        const q = search.toLowerCase();
        return (
          d.name.toLowerCase().includes(q) ||
          d.device_id.toLowerCase().includes(q) ||
          d.os_version.toLowerCase().includes(q) ||
          (d.group || '').toLowerCase().includes(q) ||
          (d.tags || []).some((t) => t.toLowerCase().includes(q))
        );
      }
      return true;
    });
    return [...list].sort((a, b) => {
      const pinDiff = Number(Boolean(b.pinned)) - Number(Boolean(a.pinned));
      if (pinDiff !== 0) return pinDiff;
      const onlineDiff = Number(b.online) - Number(a.online);
      if (onlineDiff !== 0) return onlineDiff;
      return a.name.localeCompare(b.name);
    });
  }, [devices, osFilter, groupFilter, search]);

  const filteredAuditLogs = useMemo(() => {
    if (!auditQuery.trim()) return auditLogs;
    const q = auditQuery.toLowerCase();
    return auditLogs.filter(
      (l) =>
        l.actor.toLowerCase().includes(q) ||
        l.event_type.toLowerCase().includes(q) ||
        (l.remote_ip || '').toLowerCase().includes(q) ||
        l.details.toLowerCase().includes(q)
    );
  }, [auditLogs, auditQuery]);

  const onlineCount = devices.filter((d) => d.online).length;
  const publicBase = buildPublicBaseUrl(publicUrl);
  const wsUrl = buildAgentWsUrl(publicUrl);
  const agentEnrollCmd = `kestrel-agent --server "${wsUrl}" --token "${enrollToken || '<ENROLL_TOKEN>'}"`;

  const tunnelHost = useMemo(() => {
    try {
      return new URL(publicBase).host;
    } catch {
      return window.location.host;
    }
  }, [publicBase]);

  const startConnect = (
    device: DeviceSummary,
    initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat',
    backgroundOnly = false
  ) => {
    if (!device.online) {
      showToast(`${device.name} is offline. Use Wake-on-LAN if it is on your LAN.`);
      return;
    }
    if (device.pairing_code_active) {
      setPairingInput('');
      setPairingPrompt({ device, initialTab, backgroundOnly });
    } else {
      setActiveSession({ device, initialTab, backgroundOnly });
    }
  };

  const handleWol = async (device: DeviceSummary, autoConnect = false) => {
    const mac =
      device.telemetry?.mac_addresses?.[0] ||
      window.prompt('Enter MAC address (e.g. AA:BB:CC:DD:EE:FF):');
    if (!mac) return;
    try {
      const res = await api.wakeDevice(device.device_id, mac);
      if (autoConnect) {
        setWakingDevice({
          deviceId: device.device_id,
          name: device.name,
          startedAt: Date.now(),
        });
        showToast(`Waking ${device.name}… will auto-connect as soon as it boots online`);
      } else {
        showToast(
          `Wake-on-LAN sent for ${device.name} (local=${res.local_broadcast_sent}, relays=${res.relays_notified})`
        );
      }
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Wake-on-LAN failed');
    }
  };

  const handleTogglePin = async (d: DeviceSummary) => {
    const nextPinned = !d.pinned;
    setDevices((prev) =>
      prev.map((item) => (item.device_id === d.device_id ? { ...item, pinned: nextPinned } : item))
    );
    try {
      await api.updateDeviceMeta(d.device_id, {
        notes: d.notes || '',
        tags: d.tags || [],
        group: d.group || '',
        pinned: nextPinned,
        auto_curtain: Boolean(d.auto_curtain),
        auto_block_input: Boolean(d.auto_block_input),
        auto_lock_on_disconnect: Boolean(d.auto_lock_on_disconnect),
      });
      showToast(nextPinned ? `Pinned ${d.name} to top` : `Unpinned ${d.name}`);
    } catch {
      await refreshDevices(false);
    }
  };

  const toggleGlobalAlwaysPrivate = () => {
    const nextOn = !globalPrivacy.autoCurtain;
    const next: GlobalPrivacyDefaults = {
      autoCurtain: nextOn,
      autoBlockInput: nextOn,
      autoLockOnDisconnect: nextOn,
    };
    setGlobalPrivacy(next);
    saveGlobalPrivacyDefaults(next);
    showToast(
      nextOn
        ? 'Always Private ON — all connections blank remote screens, block local input & lock on exit'
        : 'Global Always Private OFF (per-PC privacy defaults still apply)'
    );
  };

  const handleRevokeDevice = async (device: DeviceSummary) => {
    if (!window.confirm(`Revoke and remove ${device.name} from your fleet?`)) return;
    try {
      await api.deleteDevice(device.device_id);
      await refreshDevices(true);
      showToast(`Revoked ${device.name}`);
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Failed to revoke device');
    }
  };

  const handleRebootDevice = async (device: DeviceSummary) => {
    if (
      !window.confirm(
        `Force-reboot ${device.name} now?\n\nAny unsaved work will be closed, and the agent will automatically reconnect once booted (even at the login screen).`
      )
    ) {
      return;
    }
    try {
      const res = await api.rebootDevice(device.device_id);
      showToast(res.message || `Reboot sent to ${device.name}`);
    } catch (e) {
      showToast(e instanceof Error ? e.message : `Failed to reboot ${device.name}`);
    }
  };

  const handleUpdateSingleAgent = async (device: DeviceSummary) => {
    try {
      const res = await api.updateDeviceAgent(device.device_id);
      showToast(res.message || `Update triggered on ${device.name}`);
    } catch (e) {
      showToast(e instanceof Error ? e.message : `Failed to trigger update on ${device.name}`);
    }
  };

  const handleUpdateAllAgents = async () => {
    setUpdatingAllAgents(true);
    try {
      const res = await api.updateAllAgents();
      showToast(
        res.triggered > 0
          ? `Triggered self-update on ${res.triggered} outdated agent(s) (${res.skipped_up_to_date} already current)`
          : `All ${res.skipped_up_to_date} online agents are already on v${serverVersion}`
      );
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Failed to trigger fleet update');
    } finally {
      setUpdatingAllAgents(false);
    }
  };

  const handleBulkAction = async (action: 'update' | 'reboot' | 'scan_patches') => {
    if (selectedDeviceIds.length === 0) return;
    if (
      action === 'reboot' &&
      !window.confirm(
        `Force-reboot ${selectedDeviceIds.length} selected device(s)? Unsaved work on those machines will be closed.`
      )
    ) {
      return;
    }
    setBulkBusy(true);
    try {
      const res = await api.bulkDeviceAction(selectedDeviceIds, action);
      showToast(
        `Bulk ${action.replace('_', ' ')}: ${res.succeeded}/${res.total} succeeded`
      );
      if (action === 'scan_patches') {
        setNav('rmm');
      }
      setSelectMode(false);
      setSelectedDeviceIds([]);
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Bulk action failed');
    } finally {
      setBulkBusy(false);
    }
  };

  const savePolicyPatch = async (patch: Partial<FleetPolicies>) => {
    if (!policies) return;
    const next: FleetPolicies = { ...policies, ...patch };
    setPolicies(next);
    try {
      const saved = await api.putPolicies(next);
      setPolicies(saved);
      showToast('Fleet policy saved');
    } catch {
      showToast('Failed to save fleet policy');
    }
  };

  const exportAuditCsv = () => {
    const csvCell = (val: unknown) => {
      let s = String(val ?? '');
      // Neutralize Excel/Sheets formula injection prefixes
      if (/^[=+\-@\t\r]/.test(s)) {
        s = `'${s}`;
      }
      return `"${s.replace(/"/g, '""')}"`;
    };
    const header = ['id', 'timestamp', 'actor', 'event_type', 'device_id', 'remote_ip', 'details'];
    const lines = [
      header.join(','),
      ...filteredAuditLogs.map((l) =>
        [
          csvCell(l.id),
          csvCell(l.timestamp),
          csvCell(l.actor),
          csvCell(l.event_type),
          csvCell(l.device_id || ''),
          csvCell(l.remote_ip || ''),
          csvCell(l.details),
        ].join(',')
      ),
    ];
    const blob = new Blob([lines.join('\n')], { type: 'text/csv;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `kestrel-audit-${Date.now()}.csv`;
    a.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
  };

  const togglePolicyCap = async (key: keyof Capabilities) => {
    if (!policies) return;
    const next: FleetPolicies = {
      ...policies,
      default_capabilities: {
        ...policies.default_capabilities,
        [key]: !policies.default_capabilities[key],
      },
    };
    setPolicies(next);
    try {
      const saved = await api.putPolicies(next);
      setPolicies(saved);
      showToast('Capability policy saved');
    } catch {
      showToast('Failed to save policy');
    }
  };

  return (
    <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex flex-col md:flex-row">
      {/* Slim Collapsible Left Sidebar */}
      <aside
        className={`w-full ${
          sidebarCollapsed ? 'md:w-16' : 'md:w-56'
        } bg-[var(--k-surface)] border-b md:border-b-0 md:border-r border-[var(--k-border)] flex flex-col shrink-0 transition-[width] duration-200`}
      >
        <div
          className={`px-3.5 py-3.5 flex items-center ${
            sidebarCollapsed ? 'md:flex-col md:justify-center md:gap-2 md:px-2' : 'justify-between'
          } border-b border-[var(--k-border)]`}
        >
          <div className="flex items-center gap-2 min-w-0">
            <img src="/icon-192.png" alt="Kestrel" className="w-7 h-7 rounded-md shrink-0" />
            <span
              className={`font-semibold text-sm tracking-tight truncate ${
                sidebarCollapsed ? 'md:hidden' : ''
              }`}
            >
              Kestrel
            </span>
          </div>
          <div className="flex items-center gap-1">
            <span
              className={`text-[10px] font-mono px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)] ${
                sidebarCollapsed ? 'md:hidden' : ''
              }`}
            >
              v{serverVersion}
            </span>
            <button
              type="button"
              onClick={toggleSidebar}
              aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
              title={sidebarCollapsed ? 'Expand sidebar (Ctrl+B)' : 'Collapse sidebar (Ctrl+B)'}
              className="hidden md:inline-flex p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)] transition"
            >
              {sidebarCollapsed ? (
                <PanelLeftOpen className="w-3.5 h-3.5" />
              ) : (
                <PanelLeftClose className="w-3.5 h-3.5" />
              )}
            </button>
            <button
              onClick={onToggleTheme}
              aria-label="Toggle dark or light theme"
              title={theme === 'dark' ? 'Switch to Light Mode' : 'Switch to Dark Mode'}
              className="md:hidden p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]"
            >
              {theme === 'dark' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
            </button>
            <button
              onClick={async () => {
                try {
                  sessionStorage.removeItem('kestrel_active_session_v1');
                } catch {
                  // ignore
                }
                await api.logout().catch(() => {});
                setAuthToken(null, true);
                onLogout();
              }}
              aria-label="Sign out"
              title="Lock & Sign Out"
              className="md:hidden p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-red-400 hover:bg-red-500/10"
            >
              <LogOut className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        <nav className="p-2 flex md:flex-col gap-0.5 overflow-x-auto md:overflow-visible flex-1">
          {(
            [
              { id: 'devices', label: 'Devices', icon: Monitor },
              { id: 'rmm', label: 'Patches & RMM', icon: PackageCheck },
              { id: 'quick_support', label: 'Quick Support', icon: LifeBuoy },
              { id: 'downloads', label: 'Installers', icon: Download },
              { id: 'audit', label: 'Activity', icon: ScrollText },
              { id: 'plugins', label: 'Permissions', icon: SlidersHorizontal },
              { id: 'settings', label: 'Settings', icon: Settings },
            ] as const
          ).map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              onClick={() => setNav(id)}
              title={sidebarCollapsed ? label : undefined}
              aria-label={label}
              className={`flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-xs font-medium whitespace-nowrap transition ${
                sidebarCollapsed ? 'md:justify-center md:px-0' : ''
              } ${
                nav === id
                  ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] border border-[var(--k-border)]'
                  : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]/60 border border-transparent'
              }`}
            >
              <Icon className="w-3.5 h-3.5 shrink-0" />
              <span className={sidebarCollapsed ? 'md:hidden' : ''}>{label}</span>
              {id === 'rmm' && rmmStatus.runningCount > 0 && (
                <span
                  title={rmmStatus.label || 'Background RMM task running'}
                  className="ml-auto inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full bg-sky-500/20 text-sky-300 border border-sky-500/30 text-[10px] font-mono"
                >
                  <Loader2 className="w-2.5 h-2.5 animate-spin" />
                  {!sidebarCollapsed && rmmStatus.runningCount}
                </span>
              )}
            </button>
          ))}
        </nav>

        {/* Footer: Connectivity + Theme + User */}
        <div className="p-2.5 border-t border-[var(--k-border)] space-y-2 hidden md:block">
          {sidebarCollapsed ? (
            <div className="flex flex-col items-center gap-2">
              <div
                className="w-8 h-8 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex items-center justify-center"
                title={`${pangolinDetected ? 'Tunnel Ready' : 'LAN / VPN Ready'} • ${tunnelHost} • 0 Ports`}
              >
                <span className="w-2 h-2 rounded-full bg-emerald-500" />
              </div>
              <div
                className="w-7 h-7 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center text-[11px] font-semibold uppercase"
                title={ephemeral ? `${username} (RAM-Only)` : username}
              >
                {username.slice(0, 1)}
              </div>
              <button
                onClick={onToggleTheme}
                aria-label="Toggle dark or light theme"
                title={theme === 'dark' ? 'Switch to Light Mode' : 'Switch to Dark Mode'}
                className="p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]"
              >
                {theme === 'dark' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
              </button>
              <button
                onClick={async () => {
                  try {
                    sessionStorage.removeItem('kestrel_active_session_v1');
                  } catch {
                    // ignore
                  }
                  await api.logout().catch(() => {});
                  setAuthToken(null, true);
                  onLogout();
                }}
                aria-label="Sign out"
                title="Lock & Sign Out"
                className="p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-red-400 hover:bg-red-500/10"
              >
                <LogOut className="w-3.5 h-3.5" />
              </button>
            </div>
          ) : (
            <>
              <div className="p-2.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)]">
                <div className="flex items-center gap-1.5 text-[11px] font-medium text-emerald-500">
                  <span className="w-1.5 h-1.5 rounded-full bg-emerald-500" />
                  {pangolinDetected ? 'Tunnel Ready' : 'LAN / VPN Ready'}
                </div>
                <div className="text-[10px] font-mono text-[var(--k-text-muted)] truncate mt-0.5" title={tunnelHost}>
                  {tunnelHost} • 0 Ports
                </div>
              </div>

              <div className="flex items-center justify-between px-1.5 py-1 text-xs">
                <div className="flex items-center gap-2 min-w-0">
                  <div className="w-6 h-6 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center text-[11px] font-semibold uppercase">
                    {username.slice(0, 1)}
                  </div>
                  <div className="truncate">
                    <div className="font-medium text-xs truncate">{username}</div>
                    {ephemeral && <div className="text-[10px] text-amber-500">RAM-Only</div>}
                  </div>
                </div>
                <div className="flex items-center gap-0.5">
                  <button
                    onClick={onToggleTheme}
                    aria-label="Toggle dark or light theme"
                    title={theme === 'dark' ? 'Switch to Light Mode' : 'Switch to Dark Mode'}
                    className="p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]"
                  >
                    {theme === 'dark' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
                  </button>
                  <button
                    onClick={async () => {
                      try {
                        sessionStorage.removeItem('kestrel_active_session_v1');
                      } catch {
                        // ignore
                      }
                      await api.logout().catch(() => {});
                      setAuthToken(null, true);
                      onLogout();
                    }}
                    aria-label="Sign out"
                    title="Lock & Sign Out"
                    className="p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-red-400 hover:bg-red-500/10"
                  >
                    <LogOut className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            </>
          )}
        </div>
      </aside>

      {/* Main Column */}
      <div className="flex-1 flex flex-col min-w-0">
        <header className="px-4 md:px-6 py-3 border-b border-[var(--k-border)] bg-[var(--k-bg)]/95 backdrop-blur sticky top-0 z-20 flex flex-wrap items-center justify-between gap-2.5">
          <div className="flex items-center gap-2 flex-1 min-w-[200px]">
            <div className="relative flex-1 max-w-xs">
              <Search className="w-3.5 h-3.5 text-[var(--k-text-subtle)] absolute left-3 top-1/2 -translate-y-1/2" />
              <input
                ref={searchInputRef}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && search.trim()) {
                    const firstOnline = filteredDevices.find((d) => d.online);
                    if (firstOnline) {
                      e.preventDefault();
                      startConnect(firstOnline);
                    }
                  }
                }}
                placeholder="Search devices (Enter to connect)..."
                className="w-full pl-8 pr-14 py-1.5 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs text-[var(--k-text)] placeholder:text-[var(--k-text-subtle)] focus:outline-none focus:border-[var(--k-text-muted)]"
              />
              <span className="absolute right-2 top-1/2 -translate-y-1/2 text-[10px] font-mono text-[var(--k-text-subtle)] px-1.5 py-0.5 rounded bg-[var(--k-bg)] border border-[var(--k-border)]">
                Ctrl+K
              </span>
            </div>

            {nav === 'devices' && (
              <div className="hidden lg:flex items-center gap-0.5 p-0.5 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs">
                {(['all', 'windows', 'macos', 'linux', 'online'] as const).map((f) => (
                  <button
                    key={f}
                    onClick={() => setOsFilter(f)}
                    className={`px-2.5 py-1 rounded-md capitalize transition ${
                      osFilter === f
                        ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] font-medium'
                        : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                  >
                    {f === 'macos' ? 'macOS' : f}
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="flex items-center gap-2 shrink-0">
            {nav !== 'rmm' && rmmStatus.runningCount > 0 && (
              <button
                type="button"
                onClick={() => setNav('rmm')}
                className="px-2.5 py-1.5 rounded-lg bg-sky-500/15 hover:bg-sky-500/25 border border-sky-500/35 text-sky-300 text-xs font-medium inline-flex items-center gap-1.5 whitespace-nowrap shrink-0 transition"
                title="Click to view running RMM tasks"
              >
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
                <span className="hidden sm:inline">{rmmStatus.label || 'RMM task running…'}</span>
              </button>
            )}
            <button
              onClick={() => {
                setQuickJoinCode('');
                setQuickJoinOpen(true);
              }}
              className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium flex items-center gap-1.5 whitespace-nowrap shrink-0 transition"
              title="Join a Quick Support session with a 6-digit code"
            >
              <KeyRound className="w-3.5 h-3.5" />
              Join Code
            </button>

            <button
              onClick={() => setShowSupportModal(true)}
              className="px-3 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center gap-1.5 whitespace-nowrap shrink-0 transition"
            >
              <Plus className="w-3.5 h-3.5" />
              Support Link
            </button>
          </div>
        </header>

        {toast && (
          <div className="mx-4 md:mx-6 mt-3 px-3.5 py-2 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs text-[var(--k-text)] flex items-center justify-between">
            <span>{toast}</span>
          </div>
        )}

        <main className="p-4 md:p-6 flex-1">
          {nav === 'devices' && (
            <div className="space-y-4">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-2.5">
                  <h1 className="text-base font-semibold">Fleet Devices</h1>
                  <span className="text-[11px] font-mono px-2 py-0.5 rounded-md bg-[var(--k-surface)] border border-[var(--k-border)] text-[var(--k-text-muted)] tabular-nums">
                    {onlineCount} online
                  </span>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      setSelectMode((v) => !v);
                      setSelectedDeviceIds([]);
                    }}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg border text-xs font-medium transition ${
                      selectMode
                        ? 'bg-sky-500/15 border-sky-500/40 text-sky-400'
                        : 'bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                    title="Select multiple devices for bulk patch scans, updates, or reboots"
                  >
                    <CheckSquare className="w-3.5 h-3.5" />
                    {selectMode ? `Selected (${selectedDeviceIds.length})` : 'Select'}
                  </button>
                  <button
                    type="button"
                    onClick={toggleGlobalAlwaysPrivate}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg border text-xs font-medium transition ${
                      globalPrivacy.autoCurtain
                        ? 'bg-amber-500/15 border-amber-500/40 text-amber-400'
                        : 'bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border-[var(--k-border)] text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                    title="When ON, every connection automatically blanks remote monitors, blocks local mouse/keyboard, and locks on disconnect"
                  >
                    <ShieldCheck className="w-3.5 h-3.5" />
                    Always Private: {globalPrivacy.autoCurtain ? 'ON' : 'OFF'}
                  </button>
                  <button
                    onClick={() => refreshDevices(true)}
                    className="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                  >
                    <RefreshCw className={`w-3.5 h-3.5 ${refreshing ? 'animate-spin' : ''}`} />
                    Refresh
                  </button>
                </div>
              </div>

              {/* Outdated Fleet Agents Banner (1-Click Update All) */}
              {outdatedOnlineDevices.length > 0 && (
                <div className="px-3.5 py-2.5 rounded-xl bg-amber-500/10 border border-amber-500/30 flex flex-wrap items-center justify-between gap-2 text-xs">
                  <div className="flex items-center gap-2 text-amber-300">
                    <ArrowUpCircle className="w-4 h-4 shrink-0" />
                    <span>
                      <strong>{outdatedOnlineDevices.length}</strong> online agent
                      {outdatedOnlineDevices.length === 1 ? '' : 's'} running an older build than server{' '}
                      <span className="font-mono">v{serverVersion}</span>.
                    </span>
                  </div>
                  <button
                    onClick={() => void handleUpdateAllAgents()}
                    disabled={updatingAllAgents}
                    className="px-3 py-1 rounded-lg bg-amber-500 hover:bg-amber-400 text-zinc-950 font-semibold text-xs inline-flex items-center gap-1.5 disabled:opacity-50"
                  >
                    <ArrowUpCircle className="w-3.5 h-3.5" />
                    {updatingAllAgents
                      ? 'Updating…'
                      : `Update All Outdated (${outdatedOnlineDevices.length})`}
                  </button>
                </div>
              )}

              {/* Device Group Filter Chips */}
              {deviceGroups.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5 text-xs">
                  <span className="text-[11px] text-[var(--k-text-muted)] inline-flex items-center gap-1 mr-1">
                    <FolderKanban className="w-3.5 h-3.5" /> Groups:
                  </span>
                  <button
                    onClick={() => setGroupFilter('all')}
                    className={`px-2.5 py-1 rounded-md border text-xs transition ${
                      groupFilter === 'all'
                        ? 'bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)] border-transparent font-medium'
                        : 'bg-[var(--k-surface)] border-[var(--k-border)] text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                  >
                    All
                  </button>
                  {deviceGroups.map((g) => (
                    <button
                      key={g}
                      onClick={() => setGroupFilter(g)}
                      className={`px-2.5 py-1 rounded-md border text-xs transition ${
                        groupFilter === g
                          ? 'bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)] border-transparent font-medium'
                          : 'bg-[var(--k-surface)] border-[var(--k-border)] text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                      }`}
                    >
                      {g}
                    </button>
                  ))}
                </div>
              )}

              {/* Multi-Select Bulk Action Bar */}
              {selectMode && (
                <div className="px-3.5 py-2.5 rounded-xl bg-sky-500/10 border border-sky-500/30 flex flex-wrap items-center justify-between gap-2 text-xs">
                  <div className="flex items-center gap-2.5">
                    <span className="font-semibold text-sky-300">
                      {selectedDeviceIds.length} device(s) selected
                    </span>
                    <button
                      onClick={() =>
                        setSelectedDeviceIds(
                          filteredDevices
                            .filter((d) => d.online && d.access_mode === 'permanent')
                            .map((d) => d.device_id)
                        )
                      }
                      className="text-[11px] underline text-sky-300 hover:text-sky-200"
                    >
                      Select all online
                    </button>
                    {selectedDeviceIds.length > 0 && (
                      <button
                        onClick={() => setSelectedDeviceIds([])}
                        className="text-[11px] text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                      >
                        Clear
                      </button>
                    )}
                  </div>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <button
                      disabled={selectedDeviceIds.length === 0 || bulkBusy}
                      onClick={() => void handleBulkAction('scan_patches')}
                      className="px-2.5 py-1 rounded-md bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] disabled:opacity-40 text-xs font-medium"
                    >
                      Scan Patches
                    </button>
                    <button
                      disabled={selectedDeviceIds.length === 0 || bulkBusy}
                      onClick={() => void handleBulkAction('update')}
                      className="px-2.5 py-1 rounded-md bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] disabled:opacity-40 text-xs font-medium"
                    >
                      Update Agents
                    </button>
                    <button
                      disabled={selectedDeviceIds.length === 0 || bulkBusy}
                      onClick={() => void handleBulkAction('reboot')}
                      className="px-2.5 py-1 rounded-md bg-amber-500/15 hover:bg-amber-500/25 border border-amber-500/30 text-amber-300 disabled:opacity-40 text-xs font-medium"
                    >
                      Reboot Selected
                    </button>
                  </div>
                </div>
              )}

              {filteredDevices.length === 0 ? (
                <div className="p-8 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] text-center space-y-4">
                  <Monitor className="w-8 h-8 text-[var(--k-text-muted)] mx-auto" />
                  <div>
                    <h2 className="text-sm font-semibold">No Devices Yet</h2>
                    <p className="text-xs text-[var(--k-text-muted)] mt-1">
                      Install Kestrel Host Agent on any computer you want to access remotely.
                    </p>
                  </div>
                  <div className="flex items-center justify-center gap-2">
                    <button
                      onClick={() => setNav('downloads')}
                      className="px-4 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs inline-flex items-center gap-1.5"
                    >
                      <Download className="w-3.5 h-3.5" />
                      Download Host Agent
                    </button>
                    <button
                      onClick={async () => {
                        if (await copyText(agentEnrollCmd)) {
                          setCopiedCmd(true);
                          showToast('CLI command copied');
                          setTimeout(() => setCopiedCmd(false), 2000);
                        }
                      }}
                      className="px-3 py-2 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium inline-flex items-center gap-1.5"
                    >
                      {copiedCmd ? (
                        <Check className="w-3.5 h-3.5 text-emerald-500" />
                      ) : (
                        <Copy className="w-3.5 h-3.5" />
                      )}
                      Copy CLI
                    </button>
                  </div>
                </div>
              ) : (
                <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
                  {filteredDevices.map((d) => {
                    const cpu = d.telemetry?.cpu_percent ?? 0;
                    const ramPct =
                      d.telemetry && d.telemetry.ram_total_mb > 0
                        ? Math.round((d.telemetry.ram_used_mb / d.telemetry.ram_total_mb) * 100)
                        : 0;
                    return (
                      <div
                        key={d.device_id}
                        className={`rounded-xl bg-[var(--k-surface)] border p-4 flex flex-col gap-3 transition ${
                          d.online
                            ? 'border-[var(--k-border)] hover:border-[var(--k-text-muted)]'
                            : 'border-[var(--k-border)]/60 opacity-75'
                        }`}
                      >
                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between gap-2">
                            <div
                              className="flex items-center gap-2 min-w-0 flex-1 overflow-hidden"
                              title={d.device_id}
                            >
                              {selectMode && d.access_mode === 'permanent' && (
                                <input
                                  type="checkbox"
                                  checked={selectedDeviceIds.includes(d.device_id)}
                                  onChange={(e) => {
                                    setSelectedDeviceIds((prev) =>
                                      e.target.checked
                                        ? [...prev, d.device_id]
                                        : prev.filter((id) => id !== d.device_id)
                                    );
                                  }}
                                  aria-label={`Select ${d.name}`}
                                  className="accent-sky-500 shrink-0"
                                />
                              )}
                              <span
                                className={`w-2 h-2 rounded-full shrink-0 ${
                                  d.online ? 'bg-emerald-500' : 'bg-zinc-600'
                                }`}
                              />
                              <span className="font-semibold text-sm truncate">{d.name}</span>
                            </div>
                            <div className="flex items-center gap-0.5 shrink-0">
                              <button
                                onClick={() => void handleTogglePin(d)}
                                aria-label={d.pinned ? `Unpin ${d.name}` : `Pin ${d.name}`}
                                title={d.pinned ? 'Unpin favorite' : 'Pin favorite to top'}
                                className={`p-1 rounded hover:bg-[var(--k-surface-2)] ${
                                  d.pinned
                                    ? 'text-amber-400'
                                    : 'text-[var(--k-text-subtle)] hover:text-[var(--k-text)]'
                                }`}
                              >
                                <Star className={`w-3.5 h-3.5 ${d.pinned ? 'fill-amber-400' : ''}`} />
                              </button>
                              <button
                                onClick={() =>
                                  setEditingMeta({
                                    device: d,
                                    notes: d.notes || '',
                                    tagsText: (d.tags || []).join(', '),
                                    group: d.group || '',
                                    pinned: Boolean(d.pinned),
                                    autoCurtain: Boolean(d.auto_curtain),
                                    autoBlockInput: Boolean(d.auto_block_input),
                                    autoLockOnDisconnect: Boolean(d.auto_lock_on_disconnect),
                                  })
                                }
                                aria-label={`Edit settings and privacy for ${d.name}`}
                                title="Group, Notes, Tags & Auto-Privacy"
                                className="p-1 rounded text-[var(--k-text-subtle)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]"
                              >
                                <Pencil className="w-3.5 h-3.5" />
                              </button>
                              {isDeviceOutdated(d) && (
                                <button
                                  onClick={() => void handleUpdateSingleAgent(d)}
                                  aria-label={`Update agent on ${d.name}`}
                                  title={`Update Host Agent to v${serverVersion} now`}
                                  className="p-1 rounded text-amber-400 hover:bg-amber-500/15"
                                >
                                  <ArrowUpCircle className="w-3.5 h-3.5" />
                                </button>
                              )}
                              {d.online && d.access_mode === 'permanent' && (
                                <>
                                  <button
                                    onClick={() => {
                                      setRmmFocus((prev) => ({
                                        deviceId: d.device_id,
                                        nonce: prev.nonce + 1,
                                      }));
                                      setNav('rmm');
                                    }}
                                    aria-label={`Manage patches, services and scripts on ${d.name}`}
                                    title="Patches, Services & Scripts (RMM)"
                                    className="p-1 rounded text-[var(--k-text-subtle)] hover:text-sky-400 hover:bg-sky-500/10"
                                  >
                                    <Wrench className="w-3.5 h-3.5" />
                                  </button>
                                  <button
                                    onClick={() => void handleRebootDevice(d)}
                                    aria-label={`Reboot ${d.name}`}
                                    title="Force Reboot Computer (works even without opening a remote desktop)"
                                    className="p-1 rounded text-[var(--k-text-subtle)] hover:text-amber-400 hover:bg-amber-500/10"
                                  >
                                    <RotateCw className="w-3.5 h-3.5" />
                                  </button>
                                </>
                              )}
                              <button
                                onClick={() => handleRevokeDevice(d)}
                                aria-label={`Remove ${d.name}`}
                                title="Remove Device"
                                className="p-1 rounded text-[var(--k-text-subtle)] hover:text-red-400 hover:bg-red-500/10"
                              >
                                <Trash2 className="w-3.5 h-3.5" />
                              </button>
                            </div>
                          </div>

                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-bg)] border border-[var(--k-border)] text-[var(--k-text-muted)] capitalize">
                              {d.os}
                            </span>
                            {d.group && (
                              <span className="text-[10px] px-1.5 py-0.5 rounded bg-sky-500/10 border border-sky-500/25 text-sky-400">
                                {d.group}
                              </span>
                            )}
                            {d.access_mode === 'permanent' &&
                              rmmPatchMap[d.device_id] &&
                              (rmmPatchMap[d.device_id].pending_count > 0 ||
                                rmmPatchMap[d.device_id].reboot_required) && (
                                <button
                                  type="button"
                                  onClick={() => {
                                    setRmmFocus((prev) => ({
                                      deviceId: d.device_id,
                                      nonce: prev.nonce + 1,
                                    }));
                                    setNav('rmm');
                                  }}
                                  title="Open Patches & RMM for this computer"
                                  className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/15 hover:bg-amber-500/25 border border-amber-500/35 text-amber-300 font-medium"
                                >
                                  {rmmPatchMap[d.device_id].pending_count > 0
                                    ? `${rmmPatchMap[d.device_id].pending_count} updates`
                                    : 'Reboot needed'}
                                </button>
                              )}
                            {d.access_mode === 'quick_one_time' && (
                              <span className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/15 border border-amber-500/30 text-amber-500">
                                Temporary
                              </span>
                            )}
                            {(d.auto_curtain || d.auto_block_input || globalPrivacy.autoCurtain) && (
                              <span
                                title="Auto-Privacy enabled: remote monitors stay blanked on connect"
                                className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/15 border border-amber-500/35 text-amber-400 inline-flex items-center gap-0.5"
                              >
                                <MonitorOff className="w-2.5 h-2.5" />
                                Private
                              </span>
                            )}
                            {d.online &&
                              d.os === 'macos' &&
                              (d.telemetry?.input_ready === false ||
                                d.telemetry?.screen_ready === false) && (
                                <span
                                  title="Enable Kestrel Host Agent in macOS System Settings -> Privacy & Security"
                                  className="text-[10px] px-1.5 py-0.5 rounded bg-amber-500/15 border border-amber-500/40 text-amber-400"
                                >
                                  {d.telemetry?.screen_ready === false
                                    ? 'Screen Perm'
                                    : 'Input Blocked'}
                                </span>
                              )}
                          </div>
                        </div>

                        <div className="h-36 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] overflow-hidden flex items-center justify-center relative">
                          {d.telemetry?.preview_jpeg_b64 ? (
                            <img
                              src={`data:image/jpeg;base64,${d.telemetry.preview_jpeg_b64}`}
                              alt={`${d.name} preview`}
                              className="w-full h-full object-cover"
                            />
                          ) : (
                            <div className="flex flex-col items-center gap-1 text-[var(--k-text-subtle)] text-xs">
                              {d.os === 'linux' ? (
                                <Server className="w-6 h-6" />
                              ) : d.os === 'macos' ? (
                                <Laptop className="w-6 h-6" />
                              ) : (
                                <Monitor className="w-6 h-6" />
                              )}
                              <span>{d.online ? 'Ready to connect' : 'Offline'}</span>
                            </div>
                          )}
                          {d.pairing_code_active && (
                            <span className="absolute top-2 right-2 text-[10px] px-2 py-0.5 rounded bg-amber-500 text-zinc-950 font-semibold">
                              6-Digit Code
                            </span>
                          )}
                        </div>

                        <div className="flex items-center justify-between text-[11px] font-mono text-[var(--k-text-muted)] tabular-nums gap-2">
                          <span className="truncate">
                            {d.online ? (d.latency_ms != null ? `${d.latency_ms} ms` : 'Online') : 'Offline'}
                            {d.telemetry?.agent_build ? ` • v${d.telemetry.agent_build}` : ''}
                          </span>
                          <span className="shrink-0">
                            CPU <strong className="text-[var(--k-text)]">{cpu.toFixed(0)}%</strong> • RAM{' '}
                            <strong className="text-[var(--k-text)]">{ramPct}%</strong>
                          </span>
                        </div>

                        {(d.notes || (d.tags && d.tags.length > 0)) && (
                          <div className="space-y-1">
                            {d.tags && d.tags.length > 0 && (
                              <div className="flex flex-wrap gap-1">
                                {d.tags.map((t) => (
                                  <span
                                    key={t}
                                    className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)]"
                                  >
                                    {t}
                                  </span>
                                ))}
                              </div>
                            )}
                            {d.notes && (
                              <p className="text-[11px] text-[var(--k-text-muted)] line-clamp-2">
                                {d.notes}
                              </p>
                            )}
                          </div>
                        )}

                        <div
                          className={`grid ${
                            d.online && policies?.system_inspector_enabled === false
                              ? 'grid-cols-3'
                              : 'grid-cols-4'
                          } gap-1.5 pt-0.5`}
                        >
                          {d.online ? (
                            <>
                              <button
                                onClick={() => startConnect(d)}
                                className="py-1.5 px-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-[11px] inline-flex items-center justify-center gap-1 whitespace-nowrap transition"
                              >
                                <MonitorPlay className="w-3 h-3 shrink-0" />
                                Connect
                              </button>
                              {policies?.system_inspector_enabled !== false && (
                                <button
                                  onClick={() => startConnect(d, 'info', true)}
                                  className="py-1.5 px-1.5 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[11px] font-medium flex items-center justify-center gap-1 whitespace-nowrap"
                                  title="Background System Info — Hardware, Serial Number, Disks & Processes (No Screen Stream)"
                                >
                                  <Cpu className="w-3 h-3 shrink-0" />
                                  Info
                                </button>
                              )}
                              <button
                                onClick={() => startConnect(d, 'terminal', true)}
                                className="py-1.5 px-1.5 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[11px] font-medium flex items-center justify-center gap-1 whitespace-nowrap"
                                title="Background PowerShell / Bash Terminal (No Screen Stream)"
                              >
                                <Terminal className="w-3 h-3 shrink-0" />
                                Shell
                              </button>
                              <button
                                onClick={() => startConnect(d, 'files', true)}
                                className="py-1.5 px-1.5 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[11px] font-medium flex items-center justify-center gap-1 whitespace-nowrap"
                                title="Background Encrypted File Transfer (No Screen Stream)"
                              >
                                <FolderOpen className="w-3 h-3 shrink-0" />
                                Files
                              </button>
                            </>
                          ) : wakingDevice?.deviceId === d.device_id ? (
                            <div className="col-span-4 flex items-center gap-1.5">
                              <div className="flex-1 py-1.5 px-2.5 rounded-lg bg-cyan-500/10 border border-cyan-500/30 text-cyan-400 text-xs font-medium flex items-center justify-center gap-1.5">
                                <RefreshCw className="w-3.5 h-3.5 animate-spin" />
                                Waking &amp; auto-connecting…
                              </div>
                              <button
                                onClick={() => setWakingDevice(null)}
                                className="px-2.5 py-1.5 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                              >
                                Cancel
                              </button>
                            </div>
                          ) : (
                            <>
                              <button
                                onClick={() => void handleWol(d, true)}
                                className="col-span-3 py-1.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] text-xs font-medium flex items-center justify-center gap-1.5 transition"
                                title="Send Wake-on-LAN and automatically connect as soon as this PC comes online"
                              >
                                <Power className="w-3.5 h-3.5" />
                                Wake &amp; Connect
                              </button>
                              <button
                                onClick={() => void handleWol(d, false)}
                                className="py-1.5 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium flex items-center justify-center"
                                title="Send Wake-on-LAN packet only"
                              >
                                Wake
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
          )}

          {/* Keep RmmPanel persistently mounted so switching tabs/windows or opening remote sessions NEVER stops running scans, patch installs, or scripts */}
          <div className={nav === 'rmm' ? '' : 'hidden'}>
            <RmmPanel
              devices={devices}
              focusDeviceId={rmmFocus.deviceId}
              focusNonce={rmmFocus.nonce}
              onToast={showToast}
              onRebootDevice={(d) => void handleRebootDevice(d)}
              onConnectDevice={(d) => startConnect(d)}
              onPatchCacheChange={setRmmPatchMap}
              onActivityChange={setRmmStatus}
            />
          </div>

          {nav === 'quick_support' && (
            <div className="space-y-4">
              <div>
                <h1 className="text-base font-semibold">Friends & Family Quick Support</h1>
                <p className="text-xs text-[var(--k-text-muted)]">
                  Private time-limited invite links serving a zero-install helper. Use <strong>Create Support Link</strong> above to generate a new invite.
                </p>
              </div>

              <div className="space-y-2.5">
                {supportLinks.map((link) => {
                  const full = `${publicBase}/help/${link.token}`;
                  return (
                    <div
                      key={link.token}
                      className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-wrap items-center justify-between gap-3"
                    >
                      <div className="min-w-0">
                        <div className="font-semibold text-sm">{link.label}</div>
                        <div className="text-xs font-mono text-[var(--k-text-muted)] truncate mt-0.5">
                          {full}
                        </div>
                        <div className="text-[11px] text-[var(--k-text-subtle)] mt-1">
                          Expires {new Date(link.expires_at).toLocaleString()} • Used {link.used_count}× •{' '}
                          {link.allow_permanent ? 'Quick + Permanent Allowed' : 'One-Time Only'}
                        </div>
                      </div>
                      <div className="flex items-center gap-2 shrink-0">
                        <button
                          onClick={async () => {
                            if (await copyText(full)) showToast('Support link copied');
                          }}
                          className="px-3 py-1.5 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium whitespace-nowrap"
                        >
                          Copy URL
                        </button>
                        <button
                          onClick={async () => {
                            try {
                              await api.deleteSupportLink(link.token);
                              setSupportLinks((prev) => prev.filter((l) => l.token !== link.token));
                              showToast('Support link removed');
                            } catch (e) {
                              showToast(e instanceof Error ? e.message : 'Failed to delete support link');
                            }
                          }}
                          aria-label="Delete support link"
                          className="p-1.5 rounded-lg bg-red-500/10 border border-red-500/20 text-red-400 hover:bg-red-500/20"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>
                  );
                })}
                {supportLinks.length === 0 && (
                  <div className="p-8 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] text-center text-xs text-[var(--k-text-muted)]">
                    No active support invites. Click <strong>Create Support Link</strong> in the top bar to share one.
                  </div>
                )}
              </div>
            </div>
          )}

          {nav === 'downloads' && (
            <DownloadsPanel
              publicUrl={publicUrl}
              enrollToken={enrollToken}
              onToast={showToast}
            />
          )}

          {nav === 'audit' && (
            <div className="space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h1 className="text-base font-semibold">Security Audit Logs</h1>
                  <p className="text-xs text-[var(--k-text-muted)]">
                    Append-only timeline of vault logins, QR approvals, E2EE sessions, and device events.
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <input
                    value={auditQuery}
                    onChange={(e) => setAuditQuery(e.target.value)}
                    placeholder="Filter actor, event, IP..."
                    className="px-3 py-1.5 rounded-lg bg-[var(--k-surface)] border border-[var(--k-border)] text-xs focus:outline-none focus:border-[var(--k-text-muted)]"
                  />
                  <button
                    onClick={() => api.listAuditLogs().then(setAuditLogs).catch(() => {})}
                    className="p-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)]"
                    title="Refresh Logs"
                    aria-label="Refresh Logs"
                  >
                    <RefreshCw className="w-3.5 h-3.5" />
                  </button>
                  <button
                    onClick={exportAuditCsv}
                    className="px-3 py-1.5 rounded-lg bg-[var(--k-surface)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium whitespace-nowrap"
                  >
                    Export CSV
                  </button>
                </div>
              </div>

              <div className="rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] overflow-x-auto">
                <table className="w-full text-left text-xs">
                  <thead className="bg-[var(--k-surface-2)] border-b border-[var(--k-border)] text-[var(--k-text-muted)]">
                    <tr>
                      <th className="px-4 py-2.5 font-medium">Timestamp</th>
                      <th className="px-4 py-2.5 font-medium">Actor</th>
                      <th className="px-4 py-2.5 font-medium">Event</th>
                      <th className="px-4 py-2.5 font-medium">IP</th>
                      <th className="px-4 py-2.5 font-medium">Details</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[var(--k-border)]">
                    {filteredAuditLogs.map((log) => (
                      <tr key={log.id} className="hover:bg-[var(--k-surface-2)]/40">
                        <td className="px-4 py-2 font-mono text-[11px] text-[var(--k-text-muted)] whitespace-nowrap tabular-nums">
                          {new Date(log.timestamp).toLocaleString()}
                        </td>
                        <td className="px-4 py-2 font-medium">{log.actor}</td>
                        <td className="px-4 py-2">
                          <span className="px-2 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] font-mono text-[11px]">
                            {log.event_type}
                          </span>
                        </td>
                        <td className="px-4 py-2 font-mono text-[11px] text-[var(--k-text-muted)]">
                          {log.remote_ip || '—'}
                        </td>
                        <td className="px-4 py-2 text-[var(--k-text-muted)]">{log.details}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {nav === 'plugins' && (
            <div className="space-y-4 max-w-5xl">
              <div>
                <h1 className="text-base font-semibold">Default Permissions</h1>
                <p className="text-xs text-[var(--k-text-muted)]">
                  Choose which features are allowed by default when connecting to your computers.
                </p>
              </div>
              <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-3">
                {(
                  [
                    {
                      key: 'view_screen',
                      icon: Monitor,
                      name: 'Screen Viewing',
                      desc: 'High-speed H.264 video and crisp 4:4:4 photo/video editing frames.',
                    },
                    {
                      key: 'input_control',
                      icon: MousePointerClick,
                      name: 'Mouse & Keyboard',
                      desc: 'Remote pointer, keyboard, voice dictation, and mobile trackpad.',
                    },
                    {
                      key: 'clipboard',
                      icon: Clipboard,
                      name: 'Two-Way Clipboard',
                      desc: 'Copy and paste seamlessly between your device and the remote PC.',
                    },
                    {
                      key: 'file_transfer',
                      icon: FolderOpen,
                      name: 'File Transfer',
                      desc: 'Encrypted upload and download with integrity checks.',
                    },
                    {
                      key: 'shell',
                      icon: Terminal,
                      name: 'Background Shell',
                      desc: 'PowerShell / Bash terminal without opening the remote screen.',
                    },
                    {
                      key: 'audio',
                      icon: Volume2,
                      name: 'System Audio',
                      desc: 'Stream remote stereo audio during video editing or playback.',
                    },
                    {
                      key: 'privacy_curtain',
                      icon: MonitorOff,
                      name: 'Screen Blank & Input Lock',
                      desc: 'Black out physical monitors and disable remote mouse/keyboard.',
                    },
                    {
                      key: 'annotation',
                      icon: MessageSquare,
                      name: 'Chat & Laser Pointer',
                      desc: 'Encrypted chat and on-screen pointer during support sessions.',
                    },
                  ] as const
                ).map((item) => {
                  const enabled = policies ? policies.default_capabilities[item.key] : true;
                  const CapIcon = item.icon;
                  return (
                    <div
                      key={item.key}
                      className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] flex flex-col justify-between gap-3"
                    >
                      <div className="space-y-2">
                        <div className="flex items-center justify-between gap-2">
                          <div className="w-8 h-8 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center">
                            <CapIcon className="w-4 h-4 text-[var(--k-text)]" />
                          </div>
                          <button
                            onClick={() => togglePolicyCap(item.key)}
                            className={`px-2.5 py-0.5 rounded-md text-[11px] font-medium border transition ${
                              enabled
                                ? 'bg-emerald-500/10 text-emerald-500 border-emerald-500/25'
                                : 'bg-[var(--k-bg)] text-[var(--k-text-subtle)] border-[var(--k-border)]'
                            }`}
                          >
                            {enabled ? 'Enabled' : 'Disabled'}
                          </button>
                        </div>
                        <div className="font-semibold text-sm">{item.name}</div>
                        <p className="text-xs text-[var(--k-text-muted)] leading-snug">{item.desc}</p>
                      </div>
                    </div>
                  );
                })}
              </div>

              {/* Fleet Security Policies (enforced live on server & console) */}
              {policies && (
                <div className="p-4 rounded-xl bg-[var(--k-surface)] border border-[var(--k-border)] space-y-3">
                  <div className="text-sm font-semibold">Fleet Security &amp; Session Policies</div>
                  <div className="grid grid-cols-1 md:grid-cols-3 gap-3 text-xs">
                    <label className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex items-center justify-between gap-2 cursor-pointer">
                      <span>
                        <strong className="block">Require 6-Digit Quick Support Code</strong>
                        <span className="text-[11px] text-[var(--k-text-muted)]">
                          Enforced on relay &amp; host for temporary guests.
                        </span>
                      </span>
                      <input
                        type="checkbox"
                        checked={policies.require_6digit_for_quick_support}
                        onChange={(e) =>
                          void savePolicyPatch({
                            require_6digit_for_quick_support: e.target.checked,
                          })
                        }
                      />
                    </label>
                    <label className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex items-center justify-between gap-2 cursor-pointer">
                      <span>
                        <strong className="block">System Hardware Inspector</strong>
                        <span className="text-[11px] text-[var(--k-text-muted)]">
                          Enable hardware, serial, disk &amp; process inventory.
                        </span>
                      </span>
                      <input
                        type="checkbox"
                        checked={policies.system_inspector_enabled}
                        onChange={(e) =>
                          void savePolicyPatch({ system_inspector_enabled: e.target.checked })
                        }
                      />
                    </label>
                    <div className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] flex items-center justify-between gap-2">
                      <span>
                        <strong className="block">Console Idle Auto-Lock</strong>
                        <span className="text-[11px] text-[var(--k-text-muted)]">
                          Auto-sign out inactive dashboard sessions.
                        </span>
                      </span>
                      <select
                        value={policies.idle_lock_minutes}
                        onChange={(e) =>
                          void savePolicyPatch({ idle_lock_minutes: Number(e.target.value) })
                        }
                        className="px-2 py-1 rounded bg-[var(--k-surface)] border border-[var(--k-border)] text-xs"
                      >
                        <option value={0}>Off</option>
                        <option value={5}>5 min</option>
                        <option value={15}>15 min</option>
                        <option value={30}>30 min</option>
                        <option value={60}>60 min</option>
                      </select>
                    </div>
                  </div>
                </div>
              )}
            </div>
          )}

          {nav === 'settings' && (
            <SettingsPanel
              enrollToken={enrollToken}
              publicUrl={publicUrl}
              totpEnabled={totpEnabled}
              onTotpChange={onTotpChange}
              onEnrollTokenRotated={onEnrollTokenChange}
              onToast={showToast}
            />
          )}
        </main>
      </div>

      {editingMeta && (
        <div className="fixed inset-0 z-50 bg-black/65 backdrop-blur-xs flex items-center justify-center p-4">
          <div
            role="dialog"
            aria-modal="true"
            className="w-full max-w-md bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-5 space-y-3.5"
          >
            <h2 className="text-sm font-semibold">Settings &amp; Privacy — {editingMeta.device.name}</h2>
            <div>
              <label className="block text-xs text-[var(--k-text-muted)] mb-1">
                Device Group (for filtering &amp; bulk actions)
              </label>
              <input
                type="text"
                value={editingMeta.group}
                onChange={(e) => setEditingMeta({ ...editingMeta, group: e.target.value })}
                placeholder="e.g. Home PCs, Work, Servers, Macs"
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
              />
            </div>
            <div>
              <label className="block text-xs text-[var(--k-text-muted)] mb-1">
                Tags (comma-separated)
              </label>
              <input
                type="text"
                value={editingMeta.tagsText}
                onChange={(e) => setEditingMeta({ ...editingMeta, tagsText: e.target.value })}
                placeholder="Home, Work, Studio, Linux"
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs"
              />
            </div>
            <div>
              <label className="block text-xs text-[var(--k-text-muted)] mb-1">Support Notes</label>
              <textarea
                rows={2}
                value={editingMeta.notes}
                onChange={(e) => setEditingMeta({ ...editingMeta, notes: e.target.value })}
                placeholder="e.g. Purchase date, GPU model, warranty or BitLocker hint..."
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs resize-none"
              />
            </div>
            <div className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-2">
              <div className="text-xs font-semibold flex items-center gap-1.5 text-amber-400">
                <MonitorOff className="w-3.5 h-3.5" />
                Auto-Privacy Defaults (synced to server)
              </div>
              <label className="flex items-start gap-2 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={editingMeta.autoCurtain}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, autoCurtain: e.target.checked })
                  }
                  className="mt-0.5 accent-amber-500"
                />
                <span>
                  <strong className="text-[var(--k-text)]">Always blank remote screens on connect</strong>
                  <span className="block text-[11px] text-[var(--k-text-muted)]">
                    Keeps physical monitors dark while you work remotely (fail-safe restores on disconnect).
                  </span>
                </span>
              </label>
              <label className="flex items-start gap-2 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={editingMeta.autoBlockInput}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, autoBlockInput: e.target.checked })
                  }
                  className="mt-0.5 accent-amber-500"
                />
                <span>
                  <strong className="text-[var(--k-text)]">Always block local mouse &amp; keyboard</strong>
                </span>
              </label>
              <label className="flex items-start gap-2 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={editingMeta.autoLockOnDisconnect}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, autoLockOnDisconnect: e.target.checked })
                  }
                  className="mt-0.5 accent-amber-500"
                />
                <span>
                  <strong className="text-[var(--k-text)]">Always lock remote PC on disconnect</strong>
                </span>
              </label>
            </div>
            <div className="flex gap-2">
              <button
                onClick={() => setEditingMeta(null)}
                className="flex-1 py-2 rounded-lg bg-[var(--k-surface-2)] text-xs font-medium"
              >
                Cancel
              </button>
              <button
                onClick={async () => {
                  const tags = editingMeta.tagsText
                    .split(',')
                    .map((t) => t.trim())
                    .filter(Boolean);
                  try {
                    await api.updateDeviceMeta(editingMeta.device.device_id, {
                      notes: editingMeta.notes,
                      tags,
                      group: editingMeta.group.trim(),
                      pinned: editingMeta.pinned,
                      auto_curtain: editingMeta.autoCurtain,
                      auto_block_input: editingMeta.autoBlockInput,
                      auto_lock_on_disconnect: editingMeta.autoLockOnDisconnect,
                    });
                    setEditingMeta(null);
                    await refreshDevices(true);
                    showToast('Device settings & privacy defaults saved');
                  } catch (e) {
                    showToast(e instanceof Error ? e.message : 'Failed to save device settings');
                  }
                }}
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)] text-xs font-medium"
              >
                Save
              </button>
            </div>
          </div>
        </div>
      )}

      {quickJoinOpen && (() => {
        const waitingGuests = devices.filter((d) => d.online && d.pairing_code_active);
        const selectedGuest =
          waitingGuests.find((g) => g.device_id === quickJoinDeviceId) || waitingGuests[0] || null;
        return (
        <div
          className="fixed inset-0 z-50 bg-black/65 backdrop-blur-xs flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget) setQuickJoinOpen(false);
          }}
        >
          <form
            role="dialog"
            aria-modal="true"
            onSubmit={(e) => {
              e.preventDefault();
              const clean = quickJoinCode.replace(/\s+/g, '');
              if (!selectedGuest) {
                showToast('No Quick-Support host waiting online yet — ask them to open the helper first.');
                return;
              }
              setQuickJoinOpen(false);
              setActiveSession({ device: selectedGuest, pairingCode: clean });
            }}
            className="w-full max-w-sm bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-5 space-y-4"
          >
            <h2 className="text-sm font-semibold">Join Quick Support by 6-Digit Code</h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Enter the 6-digit code shown on your friend&apos;s Kestrel Quick Support window.
            </p>
            {waitingGuests.length > 1 && (
              <select
                value={selectedGuest?.device_id || ''}
                onChange={(e) => setQuickJoinDeviceId(e.target.value)}
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-xs text-[var(--k-text)]"
              >
                {waitingGuests.map((g) => (
                  <option key={g.device_id} value={g.device_id}>
                    {g.name} ({g.device_id})
                  </option>
                ))}
              </select>
            )}
            <input
              type="text"
              inputMode="numeric"
              value={quickJoinCode}
              onChange={(e) => setQuickJoinCode(e.target.value)}
              placeholder="849 217"
              autoFocus
              required
              className="w-full px-4 py-2.5 text-center text-xl font-mono tracking-widest rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] focus:outline-none focus:border-[var(--k-text-muted)]"
            />
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setQuickJoinOpen(false)}
                className="flex-1 py-2 rounded-lg bg-[var(--k-surface-2)] text-xs font-medium"
              >
                Cancel
              </button>
              <button
                type="submit"
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)] text-xs font-medium"
              >
                Connect E2EE
              </button>
            </div>
          </form>
        </div>
        );
      })()}

      {showSupportModal && (
        <SupportLinkModal
          publicUrl={publicUrl}
          onClose={() => setShowSupportModal(false)}
          onCreated={(rec) => setSupportLinks((prev) => [rec, ...prev])}
        />
      )}

      {pairingPrompt && (
        <div
          className="fixed inset-0 z-50 bg-black/65 backdrop-blur-xs flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget) setPairingPrompt(null);
          }}
        >
          <form
            role="dialog"
            aria-modal="true"
            onSubmit={(e) => {
              e.preventDefault();
              setActiveSession({
                device: pairingPrompt.device,
                initialTab: pairingPrompt.initialTab,
                pairingCode: pairingInput.replace(/\s+/g, ''),
                backgroundOnly: pairingPrompt.backgroundOnly,
              });
              setPairingPrompt(null);
            }}
            className="w-full max-w-sm bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-5 space-y-4"
          >
            <h2 className="text-sm font-semibold">
              Enter 6-Digit Code for {pairingPrompt.device.name}
            </h2>
            <p className="text-xs text-[var(--k-text-muted)]">
              Ask your friend for the one-time 6-digit code displayed in their Kestrel Quick Support window.
            </p>
            <input
              type="text"
              inputMode="numeric"
              value={pairingInput}
              onChange={(e) => setPairingInput(e.target.value)}
              placeholder="849 217"
              autoFocus
              required
              className="w-full px-4 py-2.5 text-center text-xl font-mono tracking-widest rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] focus:outline-none focus:border-[var(--k-text-muted)]"
            />
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setPairingPrompt(null)}
                className="flex-1 py-2 rounded-lg bg-[var(--k-surface-2)] text-xs font-medium"
              >
                Cancel
              </button>
              <button
                type="submit"
                className="flex-1 py-2 rounded-lg bg-[var(--k-accent-bg)] text-[var(--k-accent-fg)] text-xs font-medium"
              >
                Connect E2EE
              </button>
            </div>
          </form>
        </div>
      )}

      {activeSession && (
        <RemoteSessionView
          key={`${activeSession.device.device_id}-${activeSession.backgroundOnly ? 'bg' : 'desktop'}`}
          device={activeSession.device}
          username={username}
          allDevices={devices}
          initialTab={activeSession.initialTab}
          initialMonitor={activeSession.initialMonitor}
          pairingCode={activeSession.pairingCode}
          backgroundOnly={activeSession.backgroundOnly}
          defaultCapabilities={policies?.default_capabilities}
          onSwitchToDesktop={() =>
            setActiveSession((prev) =>
              prev ? { ...prev, backgroundOnly: false } : null
            )
          }
          onSwitchDevice={(nextDevice) => {
            if (nextDevice.pairing_code_active) {
              setActiveSession(null);
              setPairingInput('');
              setPairingPrompt({ device: nextDevice });
            } else {
              setActiveSession({ device: nextDevice });
            }
          }}
          onDeviceMetaUpdated={(deviceId, patch) => {
            setDevices((prev) =>
              prev.map((d) => (d.device_id === deviceId ? { ...d, ...patch } : d))
            );
            setActiveSession((prev) =>
              prev && prev.device.device_id === deviceId
                ? { ...prev, device: { ...prev.device, ...patch } }
                : prev
            );
          }}
          onExit={() => {
            try {
              sessionStorage.removeItem('kestrel_active_session_v1');
            } catch {
              // ignore
            }
            setActiveSession(null);
            refreshDevices(false);
          }}
        />
      )}
    </div>
  );
};
