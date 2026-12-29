import React, { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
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
  LayoutGrid,
  List,
  ChevronRight,
  Command,
  Bot,
  X,
} from 'lucide-react';
import { api, ApiError, setAuthToken } from '../lib/api';
import {
  getManualLocalDeviceId,
  GlobalPrivacyDefaults,
  isLocalComputer,
  loadGlobalPrivacyDefaults,
  probeLocalAgentIdentity,
  saveGlobalPrivacyDefaults,
  setManualLocalDeviceId,
} from '../lib/devicePrefs';
import { buildAgentWsUrl, buildPublicBaseUrl, copyText } from '../lib/clipboard';
import {
  ApprovalRequestRecord,
  AuditChainReport,
  AuditLogEntry,
  BrandingConfig,
  Capabilities,
  DevicePatchCacheEntry,
  DeviceSummary,
  FleetPolicies,
  SupportLinkRecord,
  UserRole,
} from '../lib/types';
import { SupportLinkModal } from './SupportLinkModal';
import { CommandPalette } from './CommandPalette';
import type { RmmBackgroundStatus } from './RmmPanel';

const RemoteSessionView = lazy(() =>
  import('./RemoteSessionView').then((m) => ({ default: m.RemoteSessionView }))
);
const SettingsPanel = lazy(() =>
  import('./SettingsPanel').then((m) => ({ default: m.SettingsPanel }))
);
const DownloadsPanel = lazy(() =>
  import('./DownloadsPanel').then((m) => ({ default: m.DownloadsPanel }))
);
const RmmPanel = lazy(() =>
  import('./RmmPanel').then((m) => ({ default: m.RmmPanel }))
);

interface DashboardProps {
  username: string;
  role?: UserRole;
  branding?: BrandingConfig;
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
  onBrandingUpdated?: (cfg: BrandingConfig) => void;
  onLogout: () => void;
}

type NavTab = 'devices' | 'rmm' | 'quick_support' | 'downloads' | 'audit' | 'plugins' | 'settings';
type OsFilter = 'all' | 'windows' | 'macos' | 'linux' | 'online';

export const Dashboard: React.FC<DashboardProps> = ({
  username,
  role = 'admin',
  branding,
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
  onBrandingUpdated,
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
  const [devicesView, setDevicesView] = useState<'grid' | 'list'>(() => {
    try {
      return localStorage.getItem('kestrel_devices_view') === 'list' ? 'list' : 'grid';
    } catch {
      return 'grid';
    }
  });

  const setAndSaveDevicesView = (next: 'grid' | 'list') => {
    setDevicesView(next);
    try {
      localStorage.setItem('kestrel_devices_view', next);
    } catch {
      // ignore
    }
  };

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

  type SessionEntry = {
    key: string;
    device: DeviceSummary;
    initialTab?: 'info' | 'files' | 'terminal' | 'tools' | 'chat';
    initialMonitor?: number;
    pairingCode?: string;
    backgroundOnly?: boolean;
  };
  const [openSessions, setOpenSessions] = useState<SessionEntry[]>([]);
  const [activeSessionKey, setActiveSessionKey] = useState<string | null>(null);
  const activeSession = useMemo(
    () => openSessions.find((s) => s.key === activeSessionKey) ?? null,
    [openSessions, activeSessionKey]
  );

  const setActiveSession = useCallback(
    (
      next:
        | Omit<SessionEntry, 'key'>
        | null
        | ((prev: SessionEntry | null) => Omit<SessionEntry, 'key'> | SessionEntry | null)
    ) => {
      if (typeof next === 'function') {
        setOpenSessions((prevList) => {
          const cur = prevList.find((s) => s.key === activeSessionKey) ?? null;
          const res = next(cur);
          if (!res) {
            if (cur) setActiveSessionKey(null);
            return cur ? prevList.filter((s) => s.key !== cur.key) : prevList;
          }
          const key = `${res.device.device_id}-${res.backgroundOnly ? 'bg' : 'desktop'}`;
          const entry: SessionEntry = { ...res, key };
          setActiveSessionKey(key);
          const idx = prevList.findIndex((s) => s.key === key || (cur && s.key === cur.key));
          if (idx >= 0) {
            const copy = [...prevList];
            copy[idx] = entry;
            return copy;
          }
          return [...prevList, entry];
        });
        return;
      }
      if (!next) {
        setActiveSessionKey(null);
        return;
      }
      const key = `${next.device.device_id}-${next.backgroundOnly ? 'bg' : 'desktop'}`;
      const entry: SessionEntry = { ...next, key };
      setOpenSessions((prev) => {
        const exists = prev.findIndex((s) => s.key === key);
        if (exists >= 0) {
          const copy = [...prev];
          copy[exists] = entry;
          return copy;
        }
        return [...prev, entry];
      });
      setActiveSessionKey(key);
    },
    [activeSessionKey]
  );

  const closeSessionTab = useCallback((key: string) => {
    setOpenSessions((prev) => {
      const next = prev.filter((s) => s.key !== key);
      setActiveSessionKey((curKey) => {
        if (curKey !== key) return curKey;
        return next.length > 0 ? next[next.length - 1].key : null;
      });
      return next;
    });
  }, []);

  const [paletteOpen, setPaletteOpen] = useState(false);
  const [approvals, setApprovals] = useState<ApprovalRequestRecord[]>([]);
  const [decidingApprovalId, setDecidingApprovalId] = useState<string | null>(null);
  const [auditChain, setAuditChain] = useState<AuditChainReport | null>(null);
  const [verifyingChain, setVerifyingChain] = useState(false);

  // Global Ctrl+K / Cmd+K Command Palette & periodic pending MCP approvals fetch
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((v) => !v);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  useEffect(() => {
    if (role !== 'admin') return;
    const loadApprovals = () => {
      api.listApprovals().then(setApprovals).catch(() => {});
    };
    loadApprovals();
    const t = window.setInterval(loadApprovals, 15_000);
    return () => clearInterval(t);
  }, [role]);

  const pendingApprovals = useMemo(
    () => approvals.filter((a) => a.status === 'pending'),
    [approvals]
  );

  const handleDecideApproval = async (id: string, approve: boolean) => {
    setDecidingApprovalId(id);
    try {
      const res = await api.decideApproval(id, approve);
      showToast(approve ? `Approval executed (${res.status})` : 'Approval request rejected');
      const next = await api.listApprovals();
      setApprovals(next);
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Approval action failed');
    } finally {
      setDecidingApprovalId(null);
    }
  };

  const handleVerifyAuditChain = async () => {
    setVerifyingChain(true);
    try {
      const rep = await api.verifyAuditChain();
      setAuditChain(rep);
      showToast(
        rep.valid
          ? `Audit chain verified ✓ (${rep.chained_entries}/${rep.total_entries} entries intact)`
          : `Tampering detected at audit entry #${rep.first_broken_id}!`
      );
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Chain verification failed');
    } finally {
      setVerifyingChain(false);
    }
  };

  const [editingMeta, setEditingMeta] = useState<{
    device: DeviceSummary;
    notes: string;
    tagsText: string;
    group: string;
    pinned: boolean;
    autoCurtain: boolean;
    autoBlockInput: boolean;
    autoLockOnDisconnect: boolean;
    rolloutChannel: string;
    markAsThisPc: boolean;
  } | null>(null);
  const [manualLocalDeviceId, setManualLocalDeviceIdState] = useState<string | null>(() =>
    getManualLocalDeviceId()
  );
  const [probedLocalId, setProbedLocalId] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    void probeLocalAgentIdentity().then((res) => {
      if (active && res.deviceId) {
        setProbedLocalId(res.deviceId);
      }
    });
    return () => {
      active = false;
    };
  }, []);
  const isThisPc = (d: DeviceSummary) =>
    Boolean(probedLocalId && d.device_id === probedLocalId) ||
    isLocalComputer(d, manualLocalDeviceId);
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
      // Only auto-connect `?popout=<device_id>` when launched from Kestrel Desktop Console
      // or an explicit same-origin `window.opener` popup (never from arbitrary external links!).
      const isTrustedPopoutContext =
        Boolean((window as unknown as { __KESTREL_DESKTOP__?: boolean }).__KESTREL_DESKTOP__) ||
        Boolean(window.opener);
      if (!isTrustedPopoutContext) {
        popoutConsumedRef.current = true;
        return;
      }
      const target = devices.find((d) => d.device_id === popId && d.online);
      if (target) {
        popoutConsumedRef.current = true;
        resumeConsumedRef.current = true;
        if (isThisPc(target)) {
          showToast(
            `Blocked screen connection to ${target.name} — you are currently on this computer.`
          );
          return;
        }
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
        if (!saved.backgroundOnly && isThisPc(target)) {
          sessionStorage.removeItem('kestrel_active_session_v1');
          return;
        }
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
  const [rmmVisited, setRmmVisited] = useState(false);
  const toastTimerRef = useRef<number | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const activeSessionRef = useRef(activeSession);
  activeSessionRef.current = activeSession;

  useEffect(() => {
    if (nav === 'rmm' && !rmmVisited) setRmmVisited(true);
  }, [nav, rmmVisited]);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    };
  }, []);

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 3200);
  }, []);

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
      setDevices((prev) =>
        JSON.stringify(prev) === JSON.stringify(list) ? prev : list
      );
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
    api
      .listPatchCaches()
      .then((list) => {
        const map: Record<string, DevicePatchCacheEntry> = {};
        for (const item of list) map[item.device_id] = item;
        setRmmPatchMap(map);
      })
      .catch(() => {});
    const t = window.setInterval(() => {
      if (!activeSessionRef.current && !document.hidden) {
        refreshDevices(false);
      }
    }, 8000);
    return () => clearInterval(t);
  }, []);

  // Wake & Auto-Connect: detect target coming online without recreating the interval on every poll
  useEffect(() => {
    if (!wakingDevice) return;
    const target = devices.find((d) => d.device_id === wakingDevice.deviceId);
    if (target?.online) {
      setWakingDevice(null);
      showToast(`${target.name} is awake — connecting…`);
      startConnect(target);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wakingDevice, devices]);

  useEffect(() => {
    if (!wakingDevice) return;
    const timer = window.setInterval(() => {
      if (Date.now() - wakingDevice.startedAt > 90_000) {
        setWakingDevice(null);
        showToast(`${wakingDevice.name} did not come online within 90s`);
        return;
      }
      if (!document.hidden) {
        void refreshDevices(false);
      }
    }, 2500);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wakingDevice]);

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
      const now = Date.now();
      if (now - lastActivity > 1000) lastActivity = now;
    };
    const events: Array<keyof WindowEventMap> = [
      'pointerdown',
      'pointermove',
      'keydown',
      'wheel',
      'touchstart',
    ];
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
    if (!backgroundOnly && isThisPc(device)) {
      showToast(
        `Blocked: ${device.name} is this computer (prevents mirror loops & self-lockout). Use Info, Shell, Files, or RMM instead.`
      );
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

  const handleUpdateAllAgents = async (force = false) => {
    setUpdatingAllAgents(true);
    try {
      const res = await api.updateAllAgents(force);
      showToast(
        res.triggered > 0
          ? `Update check dispatched to ${res.triggered} online agent(s) — machines with newer builds will restart cleanly`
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

  const navGroups = [
    {
      title: 'Fleet',
      items: [
        { id: 'devices' as const, label: 'Devices', icon: Monitor },
        { id: 'rmm' as const, label: 'Patches & RMM', icon: PackageCheck },
      ],
    },
    {
      title: 'Access',
      items: [
        { id: 'quick_support' as const, label: 'Quick Support', icon: LifeBuoy },
        { id: 'downloads' as const, label: 'Installers', icon: Download },
      ],
    },
    {
      title: 'System',
      items: [
        { id: 'audit' as const, label: 'Activity', icon: ScrollText },
        { id: 'plugins' as const, label: 'Permissions', icon: SlidersHorizontal },
        { id: 'settings' as const, label: 'Settings', icon: Settings },
      ],
    },
  ];

  const handleSignOut = async () => {
    try {
      sessionStorage.removeItem('kestrel_active_session_v1');
    } catch {
      // ignore
    }
    await api.logout().catch(() => {});
    setAuthToken(null, true);
    onLogout();
  };

  return (
    <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex flex-col md:flex-row">
      {/* Grounded Workspace Sidebar */}
      <aside
        className={`w-full ${
          sidebarCollapsed ? 'md:w-[58px]' : 'md:w-[228px]'
        } bg-[var(--k-rail)] border-b md:border-b-0 md:border-r border-[var(--k-border)] md:sticky md:top-0 md:h-screen flex flex-col shrink-0 transition-[width] duration-200`}
      >
        <div
          className={`h-[52px] px-3.5 flex items-center ${
            sidebarCollapsed ? 'md:justify-center md:px-2' : 'justify-between'
          } border-b border-[var(--k-border)] shrink-0`}
        >
          <div className="flex items-center gap-2.5 min-w-0">
            <img
              src={branding?.logo_data_url || '/icon-192.png'}
              alt={branding?.brand_name || 'Kestrel'}
              className="w-6 h-6 rounded shrink-0 object-contain"
            />
            <div className={`flex items-baseline gap-1.5 min-w-0 ${sidebarCollapsed ? 'md:hidden' : ''}`}>
              <span className="font-semibold text-[14px] tracking-tight truncate">
                {branding?.brand_name || 'Kestrel'}
              </span>
              <span className="text-[10px] font-mono text-[var(--k-text-subtle)]">{serverVersion}</span>
            </div>
          </div>
          <div className="flex items-center gap-0.5">
            <button
              type="button"
              onClick={toggleSidebar}
              aria-label={sidebarCollapsed ? 'Expand sidebar' : 'Collapse sidebar'}
              title={sidebarCollapsed ? 'Expand sidebar (Ctrl+B)' : 'Collapse sidebar (Ctrl+B)'}
              className={`hidden md:inline-flex p-1.5 rounded-md k-btn-ghost ${
                sidebarCollapsed ? 'md:hidden' : ''
              }`}
            >
              <PanelLeftClose className="w-3.5 h-3.5" />
            </button>
            <button
              onClick={onToggleTheme}
              aria-label="Toggle dark or light theme"
              title={theme === 'dark' ? 'Switch to Light Mode' : 'Switch to Dark Mode'}
              className="md:hidden p-1.5 rounded-md k-btn-ghost"
            >
              {theme === 'dark' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
            </button>
            <button
              onClick={() => void handleSignOut()}
              aria-label="Sign out"
              title="Lock & Sign Out"
              className="md:hidden p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-red-400 hover:bg-red-500/10"
            >
              <LogOut className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {sidebarCollapsed && (
          <div className="hidden md:flex justify-center pt-2 pb-1">
            <button
              type="button"
              onClick={toggleSidebar}
              aria-label="Expand sidebar"
              title="Expand sidebar (Ctrl+B)"
              className="p-1.5 rounded-md k-btn-ghost"
            >
              <PanelLeftOpen className="w-3.5 h-3.5" />
            </button>
          </div>
        )}

        <nav className="p-2 flex md:flex-col gap-1 md:gap-4 overflow-x-auto md:overflow-visible flex-1 k-no-scrollbar">
          {navGroups.map((group) => (
            <div key={group.title} className="flex md:flex-col gap-0.5 shrink-0 md:shrink">
              {!sidebarCollapsed && (
                <div className="hidden md:block px-2.5 pb-1 text-[10px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
                  {group.title}
                </div>
              )}
              {group.items.map(({ id, label, icon: Icon }) => {
                const active = nav === id;
                return (
                  <button
                    key={id}
                    onClick={() => setNav(id)}
                    title={sidebarCollapsed ? label : undefined}
                    aria-label={label}
                    className={`relative flex items-center gap-2.5 px-2.5 py-[7px] rounded-md text-[13px] whitespace-nowrap transition-colors ${
                      sidebarCollapsed ? 'md:justify-center md:px-0 md:w-9 md:mx-auto' : ''
                    } ${
                      active
                        ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] font-medium'
                        : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]/55'
                    }`}
                  >
                    {active && (
                      <>
                        <span className="hidden md:block absolute left-0 top-1.5 bottom-1.5 w-[2px] rounded-r bg-[var(--k-accent)]" />
                        <span className="md:hidden absolute left-2.5 right-2.5 bottom-0 h-[2px] rounded-t bg-[var(--k-accent)]" />
                      </>
                    )}
                    <Icon
                      className={`w-4 h-4 shrink-0 ${
                        active ? 'text-[var(--k-accent)]' : 'text-[var(--k-text-subtle)]'
                      }`}
                    />
                    <span className={sidebarCollapsed ? 'md:hidden' : ''}>{label}</span>
                    {id === 'rmm' && rmmStatus.runningCount > 0 && (
                      <span
                        title={rmmStatus.label || 'Background RMM task running'}
                        className="ml-auto inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-[var(--k-accent-soft)] text-[var(--k-accent)] text-[10px] font-mono"
                      >
                        <Loader2 className="w-2.5 h-2.5 animate-spin" />
                        {!sidebarCollapsed && rmmStatus.runningCount}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          ))}
        </nav>

        {/* Quiet Footer: Connectivity + User */}
        <div className="border-t border-[var(--k-border)] hidden md:block">
          {sidebarCollapsed ? (
            <div className="py-2.5 flex flex-col items-center gap-2">
              <div
                className="w-7 h-7 rounded-md flex items-center justify-center"
                title={`${pangolinDetected ? 'Tunnel Ready' : 'LAN / VPN Ready'} • ${tunnelHost} • 0 Ports`}
              >
                <span className="w-2 h-2 rounded-full bg-emerald-500" />
              </div>
              <button
                onClick={onToggleTheme}
                aria-label="Toggle dark or light theme"
                title={theme === 'dark' ? 'Switch to Light Mode' : 'Switch to Dark Mode'}
                className="p-1.5 rounded-md k-btn-ghost"
              >
                {theme === 'dark' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
              </button>
              <button
                onClick={() => void handleSignOut()}
                aria-label="Sign out"
                title="Lock & Sign Out"
                className="p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-red-400 hover:bg-red-500/10"
              >
                <LogOut className="w-3.5 h-3.5" />
              </button>
            </div>
          ) : (
            <div className="px-3.5 py-3 space-y-3">
              <div className="space-y-0.5">
                <div className="flex items-center gap-1.5 text-[11px] font-medium text-[var(--k-text-muted)]">
                  <span className="w-1.5 h-1.5 rounded-full bg-emerald-500 shrink-0" />
                  <span>{pangolinDetected ? 'Tunnel Connected' : 'LAN / VPN Ready'}</span>
                </div>
                <div
                  className="text-[11px] font-mono text-[var(--k-text-subtle)] truncate pl-3"
                  title={tunnelHost}
                >
                  {tunnelHost}
                </div>
              </div>

              <div className="flex items-center justify-between pt-2.5 border-t border-[var(--k-border-subtle)] text-xs">
                <div className="flex items-center gap-2 min-w-0">
                  <div className="w-6 h-6 rounded-full bg-[var(--k-surface-2)] border border-[var(--k-border-strong)] flex items-center justify-center text-[11px] font-semibold uppercase text-[var(--k-text)] shrink-0">
                    {username.slice(0, 1)}
                  </div>
                  <div className="truncate">
                    <div className="font-medium text-xs truncate">{username}</div>
                    {ephemeral && <div className="text-[10px] text-amber-400">RAM-Only</div>}
                  </div>
                </div>
                <div className="flex items-center gap-0.5">
                  <button
                    onClick={onToggleTheme}
                    aria-label="Toggle dark or light theme"
                    title={theme === 'dark' ? 'Switch to Light Mode' : 'Switch to Dark Mode'}
                    className="p-1.5 rounded-md k-btn-ghost"
                  >
                    {theme === 'dark' ? <Sun className="w-3.5 h-3.5" /> : <Moon className="w-3.5 h-3.5" />}
                  </button>
                  <button
                    onClick={() => void handleSignOut()}
                    aria-label="Sign out"
                    title="Lock & Sign Out"
                    className="p-1.5 rounded-md text-[var(--k-text-muted)] hover:text-red-400 hover:bg-red-500/10"
                  >
                    <LogOut className="w-3.5 h-3.5" />
                  </button>
                </div>
              </div>
            </div>
          )}
        </div>
      </aside>

      {/* Main Column */}
      <div className="flex-1 flex flex-col min-w-0">
        <header className="h-[52px] px-4 md:px-6 border-b border-[var(--k-border)] bg-[var(--k-bg)]/92 backdrop-blur-md sticky top-0 z-20 flex items-center justify-between gap-3">
          <div className="flex items-center gap-3 flex-1 min-w-0">
            <div className="relative flex-1 max-w-xs">
              <Search className="w-3.5 h-3.5 text-[var(--k-text-subtle)] absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
              <input
                ref={searchInputRef}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' && search.trim()) {
                    const firstOnline = filteredDevices.find((d) => d.online && !isThisPc(d));
                    if (firstOnline) {
                      e.preventDefault();
                      startConnect(firstOnline);
                    }
                  }
                }}
                placeholder="Search computers…"
                className="w-full h-8 pl-8 pr-14 rounded-md k-input text-xs"
              />
              <kbd className="hidden sm:inline-flex items-center px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] absolute right-1.5 top-1/2 -translate-y-1/2 text-[10px] font-mono text-[var(--k-text-subtle)] pointer-events-none">
                Ctrl K
              </kbd>
            </div>

            {nav === 'devices' && (
              <div
                className="hidden lg:inline-flex items-center p-0.5 rounded-md bg-[var(--k-surface)] border border-[var(--k-border)] text-xs"
                role="group"
                aria-label="Filter devices by OS"
              >
                {(
                  [
                    ['all', 'All'],
                    ['windows', 'Windows'],
                    ['macos', 'macOS'],
                    ['linux', 'Linux'],
                    ['online', 'Online'],
                  ] as const
                ).map(([f, label]) => (
                  <button
                    key={f}
                    onClick={() => setOsFilter(f)}
                    className={`h-7 px-2.5 rounded transition-colors ${
                      osFilter === f
                        ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] font-medium'
                        : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                    }`}
                  >
                    {label}
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {nav !== 'rmm' && rmmStatus.runningCount > 0 && (
              <button
                type="button"
                onClick={() => setNav('rmm')}
                className="h-8 px-2.5 rounded-md bg-[var(--k-accent-soft)] border border-[var(--k-accent-border)] text-[var(--k-accent)] text-xs font-medium inline-flex items-center gap-1.5 whitespace-nowrap shrink-0 transition"
                title="Click to view running RMM tasks"
              >
                <Loader2 className="w-3.5 h-3.5 animate-spin" />
                <span className="hidden sm:inline">{rmmStatus.label || 'RMM running…'}</span>
              </button>
            )}
            <button
              onClick={() => {
                setQuickJoinCode('');
                setQuickJoinOpen(true);
              }}
              className="h-8 px-2.5 rounded-md k-btn-ghost text-xs font-medium inline-flex items-center gap-1.5 whitespace-nowrap shrink-0"
              title="Join a Quick Support session with a 6-digit code"
            >
              <KeyRound className="w-3.5 h-3.5" />
              <span className="hidden sm:inline">Join Code</span>
            </button>

            <button
              onClick={() => setShowSupportModal(true)}
              className="h-8 px-3 rounded-md k-btn-secondary font-medium text-xs inline-flex items-center gap-1.5 whitespace-nowrap shrink-0"
            >
              <Plus className="w-3.5 h-3.5 text-[var(--k-accent)]" />
              Support Link
            </button>
          </div>
        </header>

        {toast && (
          <div className="fixed bottom-4 right-4 z-40 px-3.5 py-2.5 rounded-lg k-modal text-xs text-[var(--k-text)] flex items-center gap-2 max-w-sm">
            <span className="w-1.5 h-1.5 rounded-full bg-[var(--k-accent)] shrink-0" />
            <span>{toast}</span>
          </div>
        )}

        <main
          className="px-4 py-4 md:px-6 md:py-5 xl:px-8 flex-1 w-full"
          style={{ paddingBottom: 'calc(1.5rem + env(safe-area-inset-bottom, 0px))' }}
        >
          {nav === 'devices' && (
            <div className="space-y-5">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex items-baseline gap-2.5">
                  <h1 className="text-[17px] font-semibold tracking-tight">Devices</h1>
                  <span className="text-xs font-mono text-[var(--k-text-muted)] tabular-nums">
                    {onlineCount} / {devices.length} online
                  </span>
                </div>
                <div className="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => {
                      setSelectMode((v) => !v);
                      setSelectedDeviceIds([]);
                    }}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition ${
                      selectMode
                        ? 'bg-[var(--k-accent-soft)] border border-[var(--k-accent-border)] text-[var(--k-accent)]'
                        : 'k-btn-ghost'
                    }`}
                    title="Select multiple devices for bulk patch scans, updates, or reboots"
                  >
                    <CheckSquare className="w-3.5 h-3.5" />
                    {selectMode ? `Selected (${selectedDeviceIds.length})` : 'Select'}
                  </button>
                  <button
                    type="button"
                    onClick={toggleGlobalAlwaysPrivate}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-md text-xs font-medium transition ${
                      globalPrivacy.autoCurtain
                        ? 'bg-amber-500/12 border border-amber-500/35 text-amber-400'
                        : 'k-btn-ghost'
                    }`}
                    title="When ON, every connection automatically blanks remote monitors, blocks local mouse/keyboard, and locks on disconnect"
                  >
                    <ShieldCheck className="w-3.5 h-3.5" />
                    Privacy {globalPrivacy.autoCurtain ? 'On' : 'Off'}
                  </button>

                  <div className="h-4 w-px bg-[var(--k-border)] mx-0.5 hidden sm:block" />

                  <div
                    className="inline-flex items-center p-0.5 rounded-md bg-[var(--k-surface)] border border-[var(--k-border)] text-xs"
                    role="group"
                    aria-label="Device layout view"
                  >
                    <button
                      type="button"
                      onClick={() => setAndSaveDevicesView('grid')}
                      aria-label="Cards view"
                      aria-pressed={devicesView === 'grid'}
                      title="Cards view"
                      className={`px-2 py-1 rounded inline-flex items-center gap-1.5 font-medium transition-colors ${
                        devicesView === 'grid'
                          ? 'bg-[var(--k-surface-2)] text-[var(--k-text)]'
                          : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                      }`}
                    >
                      <LayoutGrid className="w-3.5 h-3.5" />
                      <span>Cards</span>
                    </button>
                    <button
                      type="button"
                      onClick={() => setAndSaveDevicesView('list')}
                      aria-label="List view"
                      aria-pressed={devicesView === 'list'}
                      title="List view"
                      className={`px-2 py-1 rounded inline-flex items-center gap-1.5 font-medium transition-colors ${
                        devicesView === 'list'
                          ? 'bg-[var(--k-surface-2)] text-[var(--k-text)]'
                          : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)]'
                      }`}
                    >
                      <List className="w-3.5 h-3.5" />
                      <span>List</span>
                    </button>
                  </div>

                  {role === 'admin' && devices.some((d) => d.online && d.access_mode === 'permanent') && (
                    <button
                      type="button"
                      onClick={() => void handleUpdateAllAgents(outdatedOnlineDevices.length === 0)}
                      disabled={updatingAllAgents}
                      className={`px-2.5 py-1.5 rounded-md text-xs font-medium inline-flex items-center gap-1.5 disabled:opacity-50 ${
                        outdatedOnlineDevices.length > 0
                          ? 'bg-amber-500/15 border border-amber-500/35 text-amber-300 hover:bg-amber-500/25'
                          : 'k-btn-secondary'
                      }`}
                      title="Push latest Kestrel Host Agent update to all online machines (verifies SHA-256 on each host)"
                    >
                      <ArrowUpCircle className={`w-3.5 h-3.5 ${updatingAllAgents ? 'animate-spin' : ''}`} />
                      <span className="hidden sm:inline">
                        {updatingAllAgents
                          ? 'Updating…'
                          : outdatedOnlineDevices.length > 0
                            ? `Update Agents (${outdatedOnlineDevices.length})`
                            : 'Update Agents'}
                      </span>
                    </button>
                  )}

                  <button
                    type="button"
                    onClick={() => setPaletteOpen(true)}
                    className="px-2.5 py-1.5 rounded-md k-btn-secondary text-xs inline-flex items-center gap-1.5"
                    title="Open Command Palette (Ctrl+K)"
                  >
                    <Command className="w-3.5 h-3.5 text-orange-400" />
                    <span className="hidden sm:inline">Quick Jump</span>
                    <kbd className="text-[10px] font-mono opacity-65">⌘K</kbd>
                  </button>

                  <button
                    onClick={() => refreshDevices(true)}
                    aria-label="Refresh devices"
                    title="Refresh devices"
                    className="p-1.5 rounded-md k-btn-ghost"
                  >
                    <RefreshCw className={`w-3.5 h-3.5 ${refreshing ? 'animate-spin' : ''}`} />
                  </button>
                </div>
              </div>

              {/* Human-in-the-Loop MCP Approval Queue Banner */}
              {role === 'admin' && pendingApprovals.length > 0 && (
                <div className="px-4 py-3 rounded-lg bg-cyan-500/10 border border-cyan-500/30 space-y-2 text-xs">
                  <div className="flex items-center gap-2 text-cyan-300 font-semibold">
                    <Bot className="w-4 h-4 shrink-0" />
                    <span>
                      {pendingApprovals.length} Pending AI / MCP Approval Request
                      {pendingApprovals.length === 1 ? '' : 's'}
                    </span>
                  </div>
                  <div className="space-y-1.5">
                    {pendingApprovals.slice(0, 4).map((apr) => (
                      <div
                        key={apr.id}
                        className="flex flex-wrap items-center justify-between gap-2 bg-black/25 rounded-md px-3 py-2 border border-white/5"
                      >
                        <div className="min-w-0">
                          <span className="font-mono text-cyan-200 uppercase text-[10px] mr-2">
                            {apr.action}
                          </span>
                          <strong className="text-[var(--k-text)]">{apr.device_name}</strong>
                          <span className="text-[var(--k-text-muted)] ml-2">
                            by {apr.requester} — {apr.reason || 'No reason provided'}
                          </span>
                        </div>
                        <div className="flex items-center gap-1.5">
                          <button
                            disabled={decidingApprovalId === apr.id}
                            onClick={() => void handleDecideApproval(apr.id, true)}
                            className="px-2.5 py-1 rounded bg-emerald-500 hover:bg-emerald-400 text-black font-semibold text-[11px] disabled:opacity-50"
                          >
                            Approve &amp; Run
                          </button>
                          <button
                            disabled={decidingApprovalId === apr.id}
                            onClick={() => void handleDecideApproval(apr.id, false)}
                            className="px-2.5 py-1 rounded bg-rose-500/20 hover:bg-rose-500/30 text-rose-300 font-medium text-[11px] disabled:opacity-50"
                          >
                            Reject
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                </div>
              )}

              {/* Outdated Fleet Agents Banner (1-Click Update All) */}
              {outdatedOnlineDevices.length > 0 && (
                <div className="px-4 py-2.5 rounded-lg bg-amber-500/8 border border-amber-500/25 flex flex-wrap items-center justify-between gap-2 text-xs">
                  <div className="flex items-center gap-2 text-amber-300">
                    <ArrowUpCircle className="w-4 h-4 shrink-0" />
                    <span>
                      <strong>{outdatedOnlineDevices.length}</strong> online agent
                      {outdatedOnlineDevices.length === 1 ? '' : 's'} behind server{' '}
                      <span className="font-mono">v{serverVersion}</span>
                    </span>
                  </div>
                  <button
                    onClick={() => void handleUpdateAllAgents()}
                    disabled={updatingAllAgents}
                    className="px-3 py-1 rounded-md bg-amber-500 hover:bg-amber-400 text-zinc-950 font-semibold text-xs inline-flex items-center gap-1.5 disabled:opacity-50"
                  >
                    <ArrowUpCircle className="w-3.5 h-3.5" />
                    {updatingAllAgents
                      ? 'Updating…'
                      : `Update All Outdated (${outdatedOnlineDevices.length})`}
                  </button>
                </div>
              )}

              {/* Device Group Filter Strip */}
              {deviceGroups.length > 0 && (
                <div className="flex flex-wrap items-center gap-1.5 text-xs">
                  <span className="text-[11px] text-[var(--k-text-subtle)] inline-flex items-center gap-1 mr-1">
                    <FolderKanban className="w-3.5 h-3.5" /> Groups
                  </span>
                  <button
                    onClick={() => setGroupFilter('all')}
                    className={`px-2.5 py-1 rounded-md text-xs transition ${
                      groupFilter === 'all'
                        ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] font-medium border border-[var(--k-border-strong)]'
                        : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface)]'
                    }`}
                  >
                    All
                  </button>
                  {deviceGroups.map((g) => (
                    <button
                      key={g}
                      onClick={() => setGroupFilter(g)}
                      className={`px-2.5 py-1 rounded-md text-xs transition ${
                        groupFilter === g
                          ? 'bg-[var(--k-surface-2)] text-[var(--k-text)] font-medium border border-[var(--k-border-strong)]'
                          : 'text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface)]'
                      }`}
                    >
                      {g}
                    </button>
                  ))}
                </div>
              )}

              {/* Multi-Select Bulk Action Bar */}
              {selectMode && (
                <div className="px-4 py-2.5 rounded-lg bg-[var(--k-surface)] border border-[var(--k-accent-border)] flex flex-wrap items-center justify-between gap-2 text-xs">
                  <div className="flex items-center gap-3">
                    <span className="font-semibold text-[var(--k-text)]">
                      {selectedDeviceIds.length} selected
                    </span>
                    <button
                      onClick={() =>
                        setSelectedDeviceIds(
                          filteredDevices
                            .filter((d) => d.online && d.access_mode === 'permanent')
                            .map((d) => d.device_id)
                        )
                      }
                      className="text-[11px] text-[var(--k-accent)] hover:underline"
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
                      className="px-2.5 py-1 rounded-md k-btn-secondary disabled:opacity-40 text-xs font-medium"
                    >
                      Scan Patches
                    </button>
                    <button
                      disabled={selectedDeviceIds.length === 0 || bulkBusy}
                      onClick={() => void handleBulkAction('update')}
                      className="px-2.5 py-1 rounded-md k-btn-secondary disabled:opacity-40 text-xs font-medium"
                    >
                      Update Agents
                    </button>
                    <button
                      disabled={selectedDeviceIds.length === 0 || bulkBusy}
                      onClick={() => void handleBulkAction('reboot')}
                      className="px-2.5 py-1 rounded-md bg-amber-500/12 hover:bg-amber-500/20 border border-amber-500/30 text-amber-400 disabled:opacity-40 text-xs font-medium"
                    >
                      Reboot Selected
                    </button>
                  </div>
                </div>
              )}

              {filteredDevices.length === 0 ? (
                <div className="py-12 px-6 rounded-lg k-panel text-center space-y-4">
                  <Monitor className="w-7 h-7 text-[var(--k-text-subtle)] mx-auto" />
                  <div className="space-y-1">
                    <h2 className="text-sm font-semibold">No computers enrolled</h2>
                    <p className="text-xs text-[var(--k-text-muted)] max-w-sm mx-auto">
                      Install Kestrel on a Windows, macOS, or Linux machine to see it here.
                    </p>
                  </div>
                  <div className="flex items-center justify-center gap-2">
                    <button
                      onClick={() => setNav('downloads')}
                      className="px-3.5 py-1.5 rounded-md k-btn-primary font-medium text-xs inline-flex items-center gap-1.5"
                    >
                      <Download className="w-3.5 h-3.5" />
                      Get Installers
                    </button>
                    <button
                      onClick={async () => {
                        if (await copyText(agentEnrollCmd)) {
                          setCopiedCmd(true);
                          showToast('CLI command copied');
                          setTimeout(() => setCopiedCmd(false), 2000);
                        }
                      }}
                      className="px-3 py-1.5 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1.5"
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
              ) : devicesView === 'list' ? (
                /* Crisp High-Density Fleet Table View */
                <div className="rounded-lg k-panel overflow-x-auto">
                  <table className="w-full text-left text-xs">
                    <thead className="border-b border-[var(--k-border)] bg-[var(--k-rail)]/60 text-[11px] uppercase tracking-wider text-[var(--k-text-subtle)]">
                      <tr>
                        <th className="px-4 py-2.5 font-medium">Computer</th>
                        <th className="px-4 py-2.5 font-medium">Status &amp; Build</th>
                        <th className="px-4 py-2.5 font-medium hidden lg:table-cell">System &amp; Path</th>
                        <th className="px-4 py-2.5 font-medium">Resources</th>
                        <th className="px-4 py-2.5 font-medium text-right">Actions</th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-[var(--k-border-subtle)]">
                      {filteredDevices.map((d) => {
                        const cpu = d.telemetry?.cpu_percent ?? 0;
                        const ramPct =
                          d.telemetry && d.telemetry.ram_total_mb > 0
                            ? Math.round((d.telemetry.ram_used_mb / d.telemetry.ram_total_mb) * 100)
                            : 0;
                        const patchInfo = d.access_mode === 'permanent' ? rmmPatchMap[d.device_id] : undefined;
                        const localSelf = isThisPc(d);
                        return (
                          <tr
                            key={d.device_id}
                            className={`group transition-colors hover:bg-[var(--k-surface-2)]/55 ${
                              !d.online ? 'opacity-65' : ''
                            }`}
                          >
                            <td className="px-4 py-3">
                              <div className="flex items-center gap-2.5">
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
                                    className="accent-[var(--k-accent)] shrink-0"
                                  />
                                )}
                                <div className="relative w-7 h-7 rounded-md bg-[var(--k-surface-2)] flex items-center justify-center shrink-0 text-[var(--k-text-muted)]">
                                  {d.os === 'linux' ? (
                                    <Server className="w-3.5 h-3.5" />
                                  ) : d.os === 'macos' ? (
                                    <Laptop className="w-3.5 h-3.5" />
                                  ) : (
                                    <Monitor className="w-3.5 h-3.5" />
                                  )}
                                  <span
                                    className={`w-2 h-2 rounded-full absolute -top-0.5 -right-0.5 ring-2 ring-[var(--k-surface)] ${
                                      d.online ? 'bg-emerald-500' : 'bg-[var(--k-text-subtle)]'
                                    }`}
                                  />
                                </div>
                                <div className="min-w-0">
                                  <div className="flex items-center gap-1.5">
                                    <span className="font-semibold text-[13px] truncate" title={d.device_id}>
                                      {d.name}
                                    </span>
                                    {localSelf && (
                                      <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--k-accent-soft)] text-[var(--k-accent)] shrink-0">
                                        This PC
                                      </span>
                                    )}
                                    {d.pinned && <Star className="w-3 h-3 text-amber-400 fill-amber-400 shrink-0" />}
                                    {d.group && (
                                      <span className="text-[11px] text-[var(--k-text-muted)]">
                                        / {d.group}
                                      </span>
                                    )}
                                  </div>
                                  <div className="text-[11px] text-[var(--k-text-subtle)] capitalize flex items-center gap-2">
                                    <span>{d.os === 'macos' ? 'macOS' : d.os}</span>
                                    {d.access_mode === 'quick_one_time' && (
                                      <span className="text-amber-400">Temporary</span>
                                    )}
                                    {(d.auto_curtain || d.auto_block_input || globalPrivacy.autoCurtain) && (
                                      <span className="text-amber-400 inline-flex items-center gap-0.5">
                                        <MonitorOff className="w-2.5 h-2.5" /> Private
                                      </span>
                                    )}
                                  </div>
                                </div>
                              </div>
                            </td>

                            <td className="px-4 py-3 whitespace-nowrap">
                              <div
                                className="font-mono text-[11px] text-[var(--k-text-muted)] tabular-nums flex items-center gap-1.5"
                                title={d.telemetry?.agent_build ? `Agent v${d.telemetry.agent_build}` : undefined}
                              >
                                <span>
                                  {d.online ? (d.latency_ms != null ? `${d.latency_ms} ms` : 'Online') : 'Offline'}
                                  {d.telemetry?.agent_build
                                    ? ` · v${d.telemetry.agent_build.replace(/\s*\(svc\)$/, '')}`
                                    : ''}
                                </span>
                                {d.rollout_channel && d.rollout_channel !== 'stable' && (
                                  <span className="text-[9px] uppercase px-1.5 py-0.5 rounded bg-cyan-500/15 text-cyan-300 border border-cyan-500/25">
                                    {d.rollout_channel}
                                  </span>
                                )}
                              </div>
                              {patchInfo && (patchInfo.pending_count > 0 || patchInfo.reboot_required) && (
                                <button
                                  type="button"
                                  onClick={() => {
                                    setRmmFocus((prev) => ({
                                      deviceId: d.device_id,
                                      nonce: prev.nonce + 1,
                                    }));
                                    setNav('rmm');
                                  }}
                                  className="mt-0.5 text-[11px] text-amber-400 hover:underline inline-flex items-center gap-0.5 font-medium"
                                >
                                  {patchInfo.pending_count > 0
                                    ? `${patchInfo.pending_count} updates`
                                    : 'Reboot required'}
                                  <ChevronRight className="w-3 h-3" />
                                </button>
                              )}
                            </td>

                            <td className="px-4 py-3 hidden lg:table-cell">
                              <div className="text-[11px] text-[var(--k-text)] truncate max-w-[260px]" title={d.os_version}>
                                {d.os_version || (d.os === 'macos' ? 'macOS' : d.os)}
                              </div>
                              <div className="text-[10px] font-mono text-[var(--k-text-subtle)] flex items-center gap-2 mt-0.5">
                                <span>{d.connection_path}</span>
                                {d.online && d.telemetry?.uptime_secs ? (
                                  <span>
                                    · up{' '}
                                    {d.telemetry.uptime_secs >= 86400
                                      ? `${Math.floor(d.telemetry.uptime_secs / 86400)}d`
                                      : `${Math.max(1, Math.floor(d.telemetry.uptime_secs / 3600))}h`}
                                  </span>
                                ) : null}
                              </div>
                            </td>

                            <td className="px-4 py-3 w-64">
                              {d.online ? (
                                <div className="space-y-1.5 font-mono text-[10px] tabular-nums">
                                  <div className="flex items-center gap-2">
                                    <span className="text-[var(--k-text-subtle)] w-8">CPU</span>
                                    <div className="flex-1 h-1 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
                                      <div
                                        className={`h-full rounded-full ${
                                          cpu >= 85
                                            ? 'bg-red-500'
                                            : cpu >= 65
                                            ? 'bg-amber-400'
                                            : 'bg-[var(--k-text-muted)]/75'
                                        }`}
                                        style={{ width: `${Math.min(100, Math.max(2, cpu))}%` }}
                                      />
                                    </div>
                                    <span className="text-[var(--k-text-muted)] w-9 text-right">
                                      {cpu.toFixed(0)}%
                                    </span>
                                  </div>
                                  <div className="flex items-center gap-2">
                                    <span className="text-[var(--k-text-subtle)] w-8">RAM</span>
                                    <div className="flex-1 h-1 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
                                      <div
                                        className={`h-full rounded-full ${
                                          ramPct >= 85
                                            ? 'bg-red-500'
                                            : ramPct >= 70
                                            ? 'bg-amber-400'
                                            : 'bg-[var(--k-text-muted)]/75'
                                        }`}
                                        style={{ width: `${Math.min(100, Math.max(2, ramPct))}%` }}
                                      />
                                    </div>
                                    <span className="text-[var(--k-text-muted)] w-9 text-right">
                                      {ramPct}%
                                    </span>
                                  </div>
                                  {d.telemetry?.disk_percent != null && (
                                    <div className="flex items-center gap-2">
                                      <span className="text-[var(--k-text-subtle)] w-8">DISK</span>
                                      <div className="flex-1 h-1 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
                                        <div
                                          className={`h-full rounded-full ${
                                            d.telemetry.disk_percent >= 90
                                              ? 'bg-red-500'
                                              : d.telemetry.disk_percent >= 78
                                              ? 'bg-amber-400'
                                              : 'bg-[var(--k-text-muted)]/75'
                                          }`}
                                          style={{
                                            width: `${Math.min(100, Math.max(2, d.telemetry.disk_percent))}%`,
                                          }}
                                        />
                                      </div>
                                      <span className="text-[var(--k-text-muted)] w-9 text-right">
                                        {Math.round(d.telemetry.disk_percent)}%
                                      </span>
                                    </div>
                                  )}
                                </div>
                              ) : (
                                <span className="text-[11px] text-[var(--k-text-subtle)]">—</span>
                              )}
                            </td>

                            <td className="px-4 py-3 text-right whitespace-nowrap">
                              <div className="inline-flex items-center justify-end gap-1">
                                {d.online ? (
                                  <>
                                    {localSelf ? (
                                      <button
                                        type="button"
                                        disabled
                                        title="You are currently on this computer — remote desktop is disabled to prevent mirror loops and self-lockout"
                                        className="px-2.5 py-1 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-subtle)] text-xs font-medium inline-flex items-center gap-1 cursor-not-allowed"
                                      >
                                        <MonitorOff className="w-3 h-3" />
                                        This PC
                                      </button>
                                    ) : (
                                      <button
                                        onClick={() => startConnect(d)}
                                        className="px-2.5 py-1 rounded-md k-btn-primary text-xs font-medium inline-flex items-center gap-1"
                                      >
                                        <MonitorPlay className="w-3 h-3" />
                                        Connect
                                      </button>
                                    )}
                                    <button
                                      onClick={() => startConnect(d, 'terminal', true)}
                                      title="Background Shell"
                                      className="p-1.5 rounded-md k-btn-ghost"
                                    >
                                      <Terminal className="w-3.5 h-3.5" />
                                    </button>
                                    <button
                                      onClick={() => startConnect(d, 'files', true)}
                                      title="Background File Transfer"
                                      className="p-1.5 rounded-md k-btn-ghost"
                                    >
                                      <FolderOpen className="w-3.5 h-3.5" />
                                    </button>
                                    {policies?.system_inspector_enabled !== false && (
                                      <button
                                        onClick={() => startConnect(d, 'info', true)}
                                        title="System Info"
                                        className="p-1.5 rounded-md k-btn-ghost"
                                      >
                                        <Cpu className="w-3.5 h-3.5" />
                                      </button>
                                    )}
                                    {d.access_mode === 'permanent' && (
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
                                          className="p-1.5 rounded-md k-btn-ghost"
                                        >
                                          <Wrench className="w-3.5 h-3.5" />
                                        </button>
                                        <button
                                          onClick={() => void handleUpdateSingleAgent(d)}
                                          aria-label={`Update Kestrel Agent on ${d.name}`}
                                          title={`Push Kestrel Agent Update to ${d.name}`}
                                          className={`p-1.5 rounded-md ${
                                            isDeviceOutdated(d)
                                              ? 'text-amber-400 hover:bg-amber-500/15'
                                              : 'text-[var(--k-text-subtle)] hover:text-cyan-400 hover:bg-cyan-500/10'
                                          }`}
                                        >
                                          <ArrowUpCircle className="w-3.5 h-3.5" />
                                        </button>
                                        <button
                                          onClick={() => void handleRebootDevice(d)}
                                          aria-label={`Reboot ${d.name}`}
                                          title="Force Reboot Computer"
                                          className="p-1.5 rounded-md text-[var(--k-text-subtle)] hover:text-amber-400 hover:bg-amber-500/10"
                                        >
                                          <RotateCw className="w-3.5 h-3.5" />
                                        </button>
                                      </>
                                    )}
                                  </>
                                ) : (
                                  <button
                                    onClick={() => void handleWol(d, true)}
                                    className="px-2.5 py-1 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1"
                                  >
                                    <Power className="w-3 h-3" />
                                    Wake
                                  </button>
                                )}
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
                                      rolloutChannel: d.rollout_channel || 'stable',
                                      markAsThisPc: manualLocalDeviceId === d.device_id,
                                    })
                                  }
                                  title="Device Settings & Privacy"
                                  className="p-1.5 rounded-md k-btn-ghost"
                                >
                                  <Pencil className="w-3.5 h-3.5" />
                                </button>
                                <button
                                  onClick={() => handleRevokeDevice(d)}
                                  title="Remove Device"
                                  className="p-1.5 rounded-md text-[var(--k-text-subtle)] hover:text-red-400 hover:bg-red-500/10"
                                >
                                  <Trash2 className="w-3.5 h-3.5" />
                                </button>
                              </div>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              ) : (
                /* Zero-Void Hardware Instrument Card Grid */
                <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4 gap-4">
                  {filteredDevices.map((d) => {
                    const cpu = d.telemetry?.cpu_percent ?? 0;
                    const ramPct =
                      d.telemetry && d.telemetry.ram_total_mb > 0
                        ? Math.round((d.telemetry.ram_used_mb / d.telemetry.ram_total_mb) * 100)
                        : 0;
                    const patchInfo = d.access_mode === 'permanent' ? rmmPatchMap[d.device_id] : undefined;
                    const localSelf = isThisPc(d);
                    const hasAlerts =
                      Boolean(d.group) ||
                      Boolean(
                        patchInfo && (patchInfo.pending_count > 0 || patchInfo.reboot_required)
                      ) ||
                      d.access_mode === 'quick_one_time' ||
                      Boolean(d.auto_curtain || d.auto_block_input || globalPrivacy.autoCurtain) ||
                      Boolean(
                        d.online &&
                          d.os === 'macos' &&
                          (d.telemetry?.input_ready === false || d.telemetry?.screen_ready === false)
                      ) ||
                      Boolean(d.pairing_code_active);

                    return (
                      <div
                        key={d.device_id}
                        className={`group rounded-lg k-panel overflow-hidden flex flex-col transition-colors ${
                          d.online
                            ? 'hover:border-[var(--k-border-strong)]'
                            : 'opacity-70'
                        }`}
                      >
                        <div className="p-4 flex-1 flex flex-col gap-3">
                          {/* Machine Identity & Quiet Utility Icons */}
                          <div className="flex items-start justify-between gap-2">
                            <div className="flex items-center gap-2.5 min-w-0 flex-1" title={d.device_id}>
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
                                  className="accent-[var(--k-accent)] shrink-0"
                                />
                              )}
                              <div className="relative w-8 h-8 rounded-md bg-[var(--k-surface-2)] flex items-center justify-center shrink-0 text-[var(--k-text-muted)]">
                                {d.os === 'linux' ? (
                                  <Server className="w-4 h-4" />
                                ) : d.os === 'macos' ? (
                                  <Laptop className="w-4 h-4" />
                                ) : (
                                  <Monitor className="w-4 h-4" />
                                )}
                                <span
                                  className={`w-2 h-2 rounded-full absolute -top-0.5 -right-0.5 ring-2 ring-[var(--k-surface)] ${
                                    d.online ? 'bg-emerald-500' : 'bg-[var(--k-text-subtle)]'
                                  }`}
                                />
                              </div>
                              <div className="min-w-0">
                                <div className="flex items-center gap-1.5">
                                  <span className="font-semibold text-[14px] leading-tight truncate">
                                    {d.name}
                                  </span>
                                  {localSelf && (
                                    <span className="text-[10px] font-medium px-1.5 py-0.5 rounded bg-[var(--k-accent-soft)] text-[var(--k-accent)] shrink-0">
                                      This PC
                                    </span>
                                  )}
                                </div>
                                <div
                                  className="text-[11px] font-mono text-[var(--k-text-muted)] tabular-nums truncate mt-0.5"
                                  title={d.telemetry?.agent_build ? `Agent v${d.telemetry.agent_build}` : undefined}
                                >
                                  <span className="font-sans">
                                    {d.os === 'macos'
                                      ? 'macOS'
                                      : d.os === 'windows'
                                      ? 'Windows'
                                      : d.os === 'linux'
                                      ? 'Linux'
                                      : d.os}
                                  </span>
                                  {' · '}
                                  {d.online
                                    ? d.latency_ms != null
                                      ? `${d.latency_ms} ms`
                                      : 'Online'
                                    : 'Offline'}
                                  {d.telemetry?.agent_build
                                    ? ` · v${d.telemetry.agent_build.split('-')[0]}`
                                    : ''}
                                </div>
                              </div>
                            </div>

                            <div className="flex items-center gap-0.5 shrink-0 opacity-75 group-hover:opacity-100 transition-opacity">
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
                                    rolloutChannel: d.rollout_channel || 'stable',
                                    markAsThisPc: manualLocalDeviceId === d.device_id,
                                  })
                                }
                                aria-label={`Edit settings and privacy for ${d.name}`}
                                title="Group, Notes, Tags & Auto-Privacy"
                                className="p-1 rounded k-btn-ghost"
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
                                    className="p-1 rounded k-btn-ghost"
                                  >
                                    <Wrench className="w-3.5 h-3.5" />
                                  </button>
                                  <button
                                    onClick={() => void handleRebootDevice(d)}
                                    aria-label={`Reboot ${d.name}`}
                                    title="Force Reboot Computer"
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

                          {/* Contextual Status Strip (only shown when non-empty) */}
                          {hasAlerts && (
                            <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[11px]">
                              {d.group && (
                                <span className="text-[var(--k-text-muted)] inline-flex items-center gap-1">
                                  <FolderKanban className="w-3 h-3 text-[var(--k-text-subtle)]" />
                                  {d.group}
                                </span>
                              )}
                              {patchInfo &&
                                (patchInfo.pending_count > 0 || patchInfo.reboot_required) && (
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
                                    className="text-amber-400 hover:underline font-medium inline-flex items-center gap-0.5"
                                  >
                                    {patchInfo.pending_count > 0
                                      ? `${patchInfo.pending_count} updates`
                                      : 'Reboot needed'}
                                    <ChevronRight className="w-3 h-3" />
                                  </button>
                                )}
                              {d.access_mode === 'quick_one_time' && (
                                <span className="text-amber-400 font-medium">Temporary</span>
                              )}
                              {d.pairing_code_active && (
                                <span className="text-amber-400 font-medium">6-Digit Code</span>
                              )}
                              {(d.auto_curtain || d.auto_block_input || globalPrivacy.autoCurtain) && (
                                <span
                                  title="Auto-Privacy enabled: remote monitors stay blanked on connect"
                                  className="text-amber-400 inline-flex items-center gap-1"
                                >
                                  <MonitorOff className="w-3 h-3" />
                                  Private
                                </span>
                              )}
                              {d.online &&
                                d.os === 'macos' &&
                                (d.telemetry?.input_ready === false ||
                                  d.telemetry?.screen_ready === false) && (
                                  <span
                                    title="Enable Kestrel Host Agent in macOS System Settings -> Privacy & Security"
                                    className="text-amber-400 font-medium"
                                  >
                                    {d.telemetry?.screen_ready === false
                                      ? 'Screen Permission Required'
                                      : 'Input Permission Required'}
                                  </span>
                                )}
                            </div>
                          )}

                          {/* Hardware Telemetry Bars */}
                          {d.online ? (
                            <div className="grid grid-cols-2 gap-3 pt-0.5">
                              <div className="space-y-1">
                                <div className="flex items-center justify-between text-[11px] font-mono tabular-nums">
                                  <span className="text-[var(--k-text-subtle)]">CPU</span>
                                  <span className="text-[var(--k-text)]">{cpu.toFixed(0)}%</span>
                                </div>
                                <div className="h-1 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
                                  <div
                                    className={`h-full rounded-full transition-all duration-300 ${
                                      cpu >= 85
                                        ? 'bg-red-500'
                                        : cpu >= 65
                                        ? 'bg-amber-400'
                                        : 'bg-[var(--k-text-muted)]/80'
                                    }`}
                                    style={{ width: `${Math.min(100, Math.max(2, cpu))}%` }}
                                  />
                                </div>
                              </div>
                              <div className="space-y-1">
                                <div className="flex items-center justify-between text-[11px] font-mono tabular-nums">
                                  <span className="text-[var(--k-text-subtle)]">RAM</span>
                                  <span className="text-[var(--k-text)]">{ramPct}%</span>
                                </div>
                                <div className="h-1 rounded-full bg-[var(--k-surface-3)] overflow-hidden">
                                  <div
                                    className={`h-full rounded-full transition-all duration-300 ${
                                      ramPct >= 85
                                        ? 'bg-red-500'
                                        : ramPct >= 70
                                        ? 'bg-amber-400'
                                        : 'bg-[var(--k-text-muted)]/80'
                                    }`}
                                    style={{ width: `${Math.min(100, Math.max(2, ramPct))}%` }}
                                  />
                                </div>
                              </div>
                            </div>
                          ) : (
                            <div className="text-[11px] text-[var(--k-text-subtle)] pt-0.5">
                              Host offline — Wake-on-LAN ready
                            </div>
                          )}

                          {(d.notes || (d.tags && d.tags.length > 0)) && (
                            <div className="space-y-1">
                              {d.tags && d.tags.length > 0 && (
                                <div className="flex flex-wrap gap-1">
                                  {d.tags.map((t) => (
                                    <span
                                      key={t}
                                      className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] text-[var(--k-text-muted)]"
                                    >
                                      #{t}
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

                          {/* Clean Primary + Ghost Action Footer */}
                          <div className="pt-2.5 mt-auto border-t border-[var(--k-border-subtle)] flex items-center justify-between gap-2">
                            {d.online ? (
                              <>
                                {localSelf ? (
                                  <button
                                    type="button"
                                    disabled
                                    title="You are currently on this computer — remote desktop is disabled to prevent mirror loops and self-lockout"
                                    className="px-3 py-1.5 rounded-md bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-subtle)] font-medium text-xs inline-flex items-center gap-1.5 whitespace-nowrap cursor-not-allowed"
                                  >
                                    <MonitorOff className="w-3.5 h-3.5 shrink-0" />
                                    This PC
                                  </button>
                                ) : (
                                  <button
                                    onClick={() => startConnect(d)}
                                    className="px-3.5 py-1.5 rounded-md k-btn-primary font-medium text-xs inline-flex items-center gap-1.5 whitespace-nowrap"
                                  >
                                    <MonitorPlay className="w-3.5 h-3.5 shrink-0" />
                                    Connect
                                  </button>
                                )}
                                <div className="flex items-center gap-0.5">
                                  {policies?.system_inspector_enabled !== false && (
                                    <button
                                      onClick={() => startConnect(d, 'info', true)}
                                      className="px-2 py-1.5 rounded-md k-btn-ghost text-xs font-medium inline-flex items-center gap-1 whitespace-nowrap"
                                      title="Background System Info — Hardware, Serial Number, Disks & Processes"
                                    >
                                      <Cpu className="w-3.5 h-3.5 shrink-0" />
                                      <span className="hidden sm:inline">Info</span>
                                    </button>
                                  )}
                                  <button
                                    onClick={() => startConnect(d, 'terminal', true)}
                                    className="px-2 py-1.5 rounded-md k-btn-ghost text-xs font-medium inline-flex items-center gap-1 whitespace-nowrap"
                                    title="Background PowerShell / Bash Terminal"
                                  >
                                    <Terminal className="w-3.5 h-3.5 shrink-0" />
                                    <span className="hidden sm:inline">Shell</span>
                                  </button>
                                  <button
                                    onClick={() => startConnect(d, 'files', true)}
                                    className="px-2 py-1.5 rounded-md k-btn-ghost text-xs font-medium inline-flex items-center gap-1 whitespace-nowrap"
                                    title="Background Encrypted File Transfer"
                                  >
                                    <FolderOpen className="w-3.5 h-3.5 shrink-0" />
                                    <span className="hidden sm:inline">Files</span>
                                  </button>
                                </div>
                              </>
                            ) : wakingDevice?.deviceId === d.device_id ? (
                              <div className="flex-1 flex items-center justify-between gap-2">
                                <div className="text-xs font-medium text-[var(--k-accent)] inline-flex items-center gap-1.5">
                                  <RefreshCw className="w-3.5 h-3.5 animate-spin" />
                                  Waking &amp; auto-connecting…
                                </div>
                                <button
                                  onClick={() => setWakingDevice(null)}
                                  className="px-2.5 py-1 rounded-md k-btn-ghost text-xs"
                                >
                                  Cancel
                                </button>
                              </div>
                            ) : (
                              <>
                                <button
                                  onClick={() => void handleWol(d, true)}
                                  className="px-3.5 py-1.5 rounded-md k-btn-secondary text-xs font-medium inline-flex items-center gap-1.5"
                                  title="Send Wake-on-LAN and automatically connect as soon as this PC comes online"
                                >
                                  <Power className="w-3.5 h-3.5 text-[var(--k-accent)]" />
                                  Wake &amp; Connect
                                </button>
                                <button
                                  onClick={() => void handleWol(d, false)}
                                  className="px-2.5 py-1.5 rounded-md k-btn-ghost text-xs font-medium"
                                  title="Send Wake-on-LAN packet only"
                                >
                                  Wake
                                </button>
                              </>
                            )}
                          </div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {/* Mount RmmPanel lazily on first visit, then keep it mounted so switching tabs/windows NEVER stops running scans, patch installs, or scripts */}
          {rmmVisited && (
            <div className={nav === 'rmm' ? '' : 'hidden'}>
              <Suspense
                fallback={
                  <div className="p-6 text-xs text-[var(--k-text-muted)]">Loading Fleet RMM…</div>
                }
              >
                <RmmPanel
                  devices={devices}
                  canOperate={role !== 'viewer'}
                  focusDeviceId={rmmFocus.deviceId}
                  focusNonce={rmmFocus.nonce}
                  onToast={showToast}
                  onRebootDevice={(d) => void handleRebootDevice(d)}
                  onConnectDevice={(d) => startConnect(d)}
                  onPatchCacheChange={setRmmPatchMap}
                  onActivityChange={setRmmStatus}
                />
              </Suspense>
            </div>
          )}

          {nav === 'quick_support' && (
            <div className="space-y-4 w-full">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h1 className="text-[17px] font-semibold tracking-tight">Quick Support</h1>
                  <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                    Time-limited invite links for one-time zero-install sessions.
                  </p>
                </div>
                <button
                  onClick={() => setShowSupportModal(true)}
                  className="px-3 py-1.5 rounded-md k-btn-primary text-xs font-medium inline-flex items-center gap-1.5"
                >
                  <Plus className="w-3.5 h-3.5" />
                  New Invite Link
                </button>
              </div>

              <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] overflow-hidden">
                {supportLinks.map((link) => {
                  const full = `${publicBase}/help/${link.token}`;
                  return (
                    <div
                      key={link.token}
                      className="px-4 py-3.5 flex flex-wrap items-center justify-between gap-3 hover:bg-[var(--k-surface-2)]/40 transition-colors"
                    >
                      <div className="min-w-0">
                        <div className="font-medium text-[13px]">{link.label}</div>
                        <div className="text-[11px] font-mono text-[var(--k-text-muted)] truncate mt-0.5">
                          {full}
                        </div>
                        <div className="text-[11px] text-[var(--k-text-subtle)] mt-1 tabular-nums">
                          Expires {new Date(link.expires_at).toLocaleString()} · Used {link.used_count}× ·{' '}
                          {link.allow_permanent ? 'Quick + Permanent' : 'One-Time'}
                        </div>
                      </div>
                      <div className="flex items-center gap-1.5 shrink-0">
                        <button
                          onClick={async () => {
                            if (await copyText(full)) showToast('Support link copied');
                          }}
                          className="px-2.5 py-1.5 rounded-md k-btn-secondary text-xs font-medium whitespace-nowrap"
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
                          className="p-1.5 rounded-md text-[var(--k-text-subtle)] hover:text-red-400 hover:bg-red-500/10"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                    </div>
                  );
                })}
                {supportLinks.length === 0 && (
                  <div className="p-10 text-center text-xs text-[var(--k-text-muted)]">
                    No active support invites. Click <strong>New Invite Link</strong> to share a temporary link.
                  </div>
                )}
              </div>
            </div>
          )}

          {nav === 'downloads' && (
            <Suspense
              fallback={
                <div className="p-6 text-xs text-[var(--k-text-muted)]">Loading Installers…</div>
              }
            >
              <DownloadsPanel
                publicUrl={publicUrl}
                enrollToken={enrollToken}
                onToast={showToast}
              />
            </Suspense>
          )}

          {nav === 'audit' && (
            <div className="space-y-4">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h1 className="text-[17px] font-semibold tracking-tight">Activity Log</h1>
                  <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                    Chronological audit trail of logins, remote sessions, and fleet actions.
                  </p>
                </div>
                <div className="flex items-center gap-2">
                  <input
                    value={auditQuery}
                    onChange={(e) => setAuditQuery(e.target.value)}
                    placeholder="Filter actor, event, IP…"
                    className="px-3 py-1.5 rounded-md k-input text-xs w-52"
                  />
                  <button
                    onClick={() => api.listAuditLogs().then(setAuditLogs).catch(() => {})}
                    className="p-1.5 rounded-md k-btn-ghost"
                    title="Refresh Logs"
                    aria-label="Refresh Logs"
                  >
                    <RefreshCw className="w-3.5 h-3.5" />
                  </button>
                  <button
                    onClick={() => void handleVerifyAuditChain()}
                    disabled={verifyingChain}
                    className={`px-3 py-1.5 rounded-md text-xs font-medium whitespace-nowrap inline-flex items-center gap-1.5 ${
                      auditChain
                        ? auditChain.valid
                          ? 'bg-emerald-500/15 text-emerald-300 border border-emerald-500/30'
                          : 'bg-rose-500/15 text-rose-300 border border-rose-500/30'
                        : 'k-btn-secondary'
                    }`}
                  >
                    <ShieldCheck className="w-3.5 h-3.5" />
                    {verifyingChain
                      ? 'Verifying…'
                      : auditChain
                        ? auditChain.valid
                          ? `Chain Verified (${auditChain.chained_entries})`
                          : `Broken at #${auditChain.first_broken_id}`
                        : 'Verify Hash Chain'}
                  </button>
                  <button
                    onClick={exportAuditCsv}
                    className="px-3 py-1.5 rounded-md k-btn-secondary text-xs font-medium whitespace-nowrap"
                  >
                    Export CSV
                  </button>
                </div>
              </div>

              <div className="rounded-lg k-panel overflow-x-auto">
                <table className="w-full text-left text-xs">
                  <thead className="bg-[var(--k-rail)]/60 border-b border-[var(--k-border)] text-[11px] uppercase tracking-wider text-[var(--k-text-subtle)]">
                    <tr>
                      <th className="px-4 py-2.5 font-medium">Timestamp</th>
                      <th className="px-4 py-2.5 font-medium">Actor</th>
                      <th className="px-4 py-2.5 font-medium">Event</th>
                      <th className="px-4 py-2.5 font-medium">IP</th>
                      <th className="px-4 py-2.5 font-medium">Details</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[var(--k-border-subtle)]">
                    {filteredAuditLogs.map((log) => (
                      <tr key={log.id} className="hover:bg-[var(--k-surface-2)]/40 transition-colors">
                        <td className="px-4 py-2.5 font-mono text-[11px] text-[var(--k-text-muted)] whitespace-nowrap tabular-nums">
                          {new Date(log.timestamp).toLocaleString()}
                        </td>
                        <td className="px-4 py-2.5 font-medium">{log.actor}</td>
                        <td className="px-4 py-2.5">
                          <span className="font-mono text-[11px] text-[var(--k-text)]">
                            {log.event_type}
                          </span>
                        </td>
                        <td className="px-4 py-2.5 font-mono text-[11px] text-[var(--k-text-muted)]">
                          {log.remote_ip || '—'}
                        </td>
                        <td className="px-4 py-2.5 text-[var(--k-text-muted)]">{log.details}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {nav === 'plugins' && (
            <div className="space-y-6 w-full">
              <div>
                <h1 className="text-[17px] font-semibold tracking-tight">Permissions</h1>
                <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                  Default capabilities and security rules enforced across remote sessions.
                </p>
              </div>

              {/* Unified Capability Switch List (zero card-soup) */}
              <section className="space-y-2">
                <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
                  Default Session Capabilities
                </h2>
                <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] overflow-hidden">
                  {(
                    [
                      {
                        key: 'view_screen',
                        icon: Monitor,
                        name: 'Screen Viewing',
                        desc: 'H.264 video stream and 4:4:4 crisp desktop mode.',
                      },
                      {
                        key: 'input_control',
                        icon: MousePointerClick,
                        name: 'Mouse & Keyboard',
                        desc: 'Remote pointer, keyboard input, and mobile trackpad.',
                      },
                      {
                        key: 'clipboard',
                        icon: Clipboard,
                        name: 'Two-Way Clipboard',
                        desc: 'Sync text, images, and copied files across sessions.',
                      },
                      {
                        key: 'file_transfer',
                        icon: FolderOpen,
                        name: 'File Transfer',
                        desc: 'End-to-end encrypted upload and download.',
                      },
                      {
                        key: 'shell',
                        icon: Terminal,
                        name: 'Background Shell',
                        desc: 'PowerShell or Bash terminal without opening a screen.',
                      },
                      {
                        key: 'audio',
                        icon: Volume2,
                        name: 'System Audio',
                        desc: 'Stream remote stereo audio to your console.',
                      },
                      {
                        key: 'privacy_curtain',
                        icon: MonitorOff,
                        name: 'Screen Blank & Input Lock',
                        desc: 'Blank physical monitors and block local input.',
                      },
                      {
                        key: 'annotation',
                        icon: MessageSquare,
                        name: 'Chat & Laser Pointer',
                        desc: 'Encrypted chat and on-screen pointer during sessions.',
                      },
                    ] as const
                  ).map((item) => {
                    const enabled = policies ? policies.default_capabilities[item.key] : true;
                    const CapIcon = item.icon;
                    return (
                      <div
                        key={item.key}
                        className="px-4 py-3 flex items-center justify-between gap-4 hover:bg-[var(--k-surface-2)]/35 transition-colors"
                      >
                        <div className="flex items-center gap-3 min-w-0">
                          <CapIcon className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
                          <div className="min-w-0">
                            <div className="text-[13px] font-medium">{item.name}</div>
                            <div className="text-xs text-[var(--k-text-muted)] truncate">
                              {item.desc}
                            </div>
                          </div>
                        </div>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={enabled}
                          aria-label={item.name}
                          onClick={() => togglePolicyCap(item.key)}
                          data-checked={enabled ? 'true' : 'false'}
                          className="k-switch"
                        >
                          <span className="k-switch-thumb" />
                        </button>
                      </div>
                    );
                  })}
                </div>
              </section>

              {/* Fleet Security Policies */}
              {policies && (
                <section className="space-y-2">
                  <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
                    Security &amp; Session Policies
                  </h2>
                  <div className="rounded-lg k-panel divide-y divide-[var(--k-border-subtle)] overflow-hidden">
                    <div className="px-4 py-3 flex items-center justify-between gap-4">
                      <div>
                        <div className="text-[13px] font-medium">Require 6-Digit Quick Support Code</div>
                        <div className="text-xs text-[var(--k-text-muted)]">
                          Enforced on relay and host for temporary guests.
                        </div>
                      </div>
                      <button
                        type="button"
                        role="switch"
                        aria-checked={policies.require_6digit_for_quick_support}
                        aria-label="Require 6-Digit Quick Support Code"
                        onClick={() =>
                          void savePolicyPatch({
                            require_6digit_for_quick_support: !policies.require_6digit_for_quick_support,
                          })
                        }
                        data-checked={policies.require_6digit_for_quick_support ? 'true' : 'false'}
                        className="k-switch"
                      >
                        <span className="k-switch-thumb" />
                      </button>
                    </div>

                    <div className="px-4 py-3 flex items-center justify-between gap-4">
                      <div>
                        <div className="text-[13px] font-medium">System Hardware Inspector</div>
                        <div className="text-xs text-[var(--k-text-muted)]">
                          Allow hardware, serial, disk, and process inspection.
                        </div>
                      </div>
                      <button
                        type="button"
                        role="switch"
                        aria-checked={policies.system_inspector_enabled}
                        aria-label="System Hardware Inspector"
                        onClick={() =>
                          void savePolicyPatch({
                            system_inspector_enabled: !policies.system_inspector_enabled,
                          })
                        }
                        data-checked={policies.system_inspector_enabled ? 'true' : 'false'}
                        className="k-switch"
                      >
                        <span className="k-switch-thumb" />
                      </button>
                    </div>

                    <div className="px-4 py-3 flex items-center justify-between gap-4">
                      <div>
                        <div className="text-[13px] font-medium">Lock Screen (Idle Auto-Lock)</div>
                        <div className="text-xs text-[var(--k-text-muted)]">
                          Automatically lock inactive dashboard sessions and require sign-in.
                        </div>
                      </div>
                      <select
                        value={policies.idle_lock_minutes}
                        onChange={(e) =>
                          void savePolicyPatch({ idle_lock_minutes: Number(e.target.value) })
                        }
                        className="px-2.5 py-1.5 rounded-md k-input text-xs min-w-[122px]"
                      >
                        <option value={0}>Never</option>
                        <option value={10}>10 minutes</option>
                        <option value={20}>20 minutes</option>
                        <option value={30}>30 minutes</option>
                        <option value={60}>1 hour</option>
                        <option value={120}>2 hours</option>
                        <option value={240}>4 hours</option>
                        {![0, 10, 20, 30, 60, 120, 240].includes(policies.idle_lock_minutes) && (
                          <option value={policies.idle_lock_minutes}>
                            {policies.idle_lock_minutes} minutes
                          </option>
                        )}
                      </select>
                    </div>
                  </div>
                </section>
              )}
            </div>
          )}

          {nav === 'settings' && (
            <Suspense
              fallback={
                <div className="p-6 text-xs text-[var(--k-text-muted)]">Loading Settings…</div>
              }
            >
              <SettingsPanel
                username={username}
                role={role}
                enrollToken={enrollToken}
                publicUrl={publicUrl}
                totpEnabled={totpEnabled}
                idleLockMinutes={policies?.idle_lock_minutes ?? 0}
                onIdleLockChange={(mins) => void savePolicyPatch({ idle_lock_minutes: mins })}
                onTotpChange={onTotpChange}
                onEnrollTokenRotated={onEnrollTokenChange}
                onBrandingUpdated={onBrandingUpdated}
                onToast={showToast}
              />
            </Suspense>
          )}
        </main>
      </div>

      {editingMeta && (
        <div
          className="fixed inset-0 z-50 bg-black/70 backdrop-blur-[2px] flex items-center justify-center p-4"
          onClick={(e) => {
            if (e.target === e.currentTarget) setEditingMeta(null);
          }}
        >
          <div
            role="dialog"
            aria-modal="true"
            className="w-full max-w-md k-modal rounded-lg p-5 space-y-4"
          >
            <div>
              <h2 className="text-sm font-semibold">{editingMeta.device.name}</h2>
              <p className="text-xs text-[var(--k-text-muted)]">Device metadata &amp; privacy defaults</p>
            </div>
            <div className="space-y-3">
              <div>
                <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                  Group
                </label>
                <input
                  type="text"
                  value={editingMeta.group}
                  onChange={(e) => setEditingMeta({ ...editingMeta, group: e.target.value })}
                  placeholder="e.g. Home PCs, Work, Servers"
                  className="w-full px-3 py-1.5 rounded-md k-input text-xs"
                />
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                  Tags (comma-separated)
                </label>
                <input
                  type="text"
                  value={editingMeta.tagsText}
                  onChange={(e) => setEditingMeta({ ...editingMeta, tagsText: e.target.value })}
                  placeholder="Home, Studio, Linux"
                  className="w-full px-3 py-1.5 rounded-md k-input text-xs"
                />
              </div>
              <div>
                <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">Notes</label>
                <textarea
                  rows={2}
                  value={editingMeta.notes}
                  onChange={(e) => setEditingMeta({ ...editingMeta, notes: e.target.value })}
                  placeholder="Hardware notes, GPU model, or location…"
                  className="w-full px-3 py-1.5 rounded-md k-input text-xs resize-none"
                />
              </div>
            </div>

            <div className="pt-3 border-t border-[var(--k-border)] space-y-2.5">
              <div className="text-[11px] font-medium uppercase tracking-[0.06em] text-[var(--k-text-subtle)]">
                Auto-Privacy Defaults
              </div>
              <label className="flex items-start gap-2.5 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={editingMeta.autoCurtain}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, autoCurtain: e.target.checked })
                  }
                  className="mt-0.5 accent-[var(--k-accent)]"
                />
                <span>
                  <span className="font-medium text-[var(--k-text)] block">Blank remote screens on connect</span>
                  <span className="text-[11px] text-[var(--k-text-muted)]">
                    Restores automatically when you disconnect.
                  </span>
                </span>
              </label>
              <label className="flex items-center gap-2.5 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={editingMeta.autoBlockInput}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, autoBlockInput: e.target.checked })
                  }
                  className="accent-[var(--k-accent)]"
                />
                <span className="font-medium text-[var(--k-text)]">Block local mouse &amp; keyboard</span>
              </label>
              <label className="flex items-center gap-2.5 text-xs cursor-pointer">
                <input
                  type="checkbox"
                  checked={editingMeta.autoLockOnDisconnect}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, autoLockOnDisconnect: e.target.checked })
                  }
                  className="accent-[var(--k-accent)]"
                />
                <span className="font-medium text-[var(--k-text)]">Lock remote PC on disconnect</span>
              </label>
              <div className="pt-1.5 border-t border-[var(--k-border-subtle)] flex items-center justify-between gap-2 text-xs">
                <span className="font-medium text-[var(--k-text)]">Update Rollout Ring</span>
                <select
                  value={editingMeta.rolloutChannel}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, rolloutChannel: e.target.value })
                  }
                  className="px-2.5 py-1 rounded-md k-input text-xs"
                >
                  <option value="stable">Stable (Production)</option>
                  <option value="canary">Canary (Early Access)</option>
                  <option value="pinned">Pinned (Manual Only)</option>
                </select>
              </div>
              <label className="flex items-start gap-2.5 text-xs cursor-pointer pt-1.5 border-t border-[var(--k-border-subtle)]">
                <input
                  type="checkbox"
                  checked={editingMeta.markAsThisPc}
                  onChange={(e) =>
                    setEditingMeta({ ...editingMeta, markAsThisPc: e.target.checked })
                  }
                  className="mt-0.5 accent-[var(--k-accent)]"
                />
                <span>
                  <span className="font-medium text-[var(--k-text)] block">
                    Mark as this computer (browser safeguard)
                  </span>
                  <span className="text-[11px] text-[var(--k-text-muted)]">
                    Blocks accidental screen self-connection on this browser. (Automatic in Kestrel Desktop Console.)
                  </span>
                </span>
              </label>
            </div>
            <div className="flex justify-end gap-2 pt-1">
              <button
                onClick={() => setEditingMeta(null)}
                className="px-3.5 py-1.5 rounded-md k-btn-secondary text-xs font-medium"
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
                    if (editingMeta.markAsThisPc) {
                      setManualLocalDeviceId(editingMeta.device.device_id);
                      setManualLocalDeviceIdState(editingMeta.device.device_id);
                    } else if (manualLocalDeviceId === editingMeta.device.device_id) {
                      setManualLocalDeviceId(null);
                      setManualLocalDeviceIdState(null);
                    }
                    await api.updateDeviceMeta(editingMeta.device.device_id, {
                      notes: editingMeta.notes,
                      tags,
                      group: editingMeta.group.trim(),
                      pinned: editingMeta.pinned,
                      auto_curtain: editingMeta.autoCurtain,
                      auto_block_input: editingMeta.autoBlockInput,
                      auto_lock_on_disconnect: editingMeta.autoLockOnDisconnect,
                      rollout_channel: editingMeta.rolloutChannel,
                    });
                    setEditingMeta(null);
                    await refreshDevices(true);
                    showToast('Device settings saved');
                  } catch (e) {
                    showToast(e instanceof Error ? e.message : 'Failed to save device settings');
                  }
                }}
                className="px-4 py-1.5 rounded-md k-btn-primary text-xs font-medium"
              >
                Save Changes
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
          className="fixed inset-0 z-50 bg-black/70 backdrop-blur-[2px] flex items-center justify-center p-4"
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
            className="w-full max-w-sm k-modal rounded-lg p-5 space-y-4"
          >
            <div>
              <h2 className="text-sm font-semibold">Join by 6-Digit Code</h2>
              <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                Enter the code shown in the Kestrel Quick Support window.
              </p>
            </div>
            {waitingGuests.length > 1 && (
              <select
                value={selectedGuest?.device_id || ''}
                onChange={(e) => setQuickJoinDeviceId(e.target.value)}
                className="w-full px-3 py-2 rounded-md k-input text-xs"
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
              className="w-full px-4 py-2.5 text-center text-xl font-mono tracking-widest rounded-md k-input"
            />
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setQuickJoinOpen(false)}
                className="flex-1 py-2 rounded-md k-btn-secondary text-xs font-medium"
              >
                Cancel
              </button>
              <button
                type="submit"
                className="flex-1 py-2 rounded-md k-btn-primary text-xs font-medium"
              >
                Connect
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
          className="fixed inset-0 z-50 bg-black/70 backdrop-blur-[2px] flex items-center justify-center p-4"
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
            className="w-full max-w-sm k-modal rounded-lg p-5 space-y-4"
          >
            <div>
              <h2 className="text-sm font-semibold">
                Pairing Code — {pairingPrompt.device.name}
              </h2>
              <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                Enter the one-time 6-digit code displayed on the remote machine.
              </p>
            </div>
            <input
              type="text"
              inputMode="numeric"
              value={pairingInput}
              onChange={(e) => setPairingInput(e.target.value)}
              placeholder="849 217"
              autoFocus
              required
              className="w-full px-4 py-2.5 text-center text-xl font-mono tracking-widest rounded-md k-input"
            />
            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => setPairingPrompt(null)}
                className="flex-1 py-2 rounded-md k-btn-secondary text-xs font-medium"
              >
                Cancel
              </button>
              <button
                type="submit"
                className="flex-1 py-2 rounded-md k-btn-primary text-xs font-medium"
              >
                Connect
              </button>
            </div>
          </form>
        </div>
      )}

      {/* Global Ctrl+K Command Palette */}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        devices={devices}
        theme={theme}
        onConnectDevice={(d, opts) => startConnect(d, opts?.initialTab, Boolean(opts?.backgroundOnly))}
        onWakeDevice={(d) => void handleWol(d, true)}
        onRebootDevice={(d) => void handleRebootDevice(d)}
        onNavigate={(t) => {
          setActiveSessionKey(null);
          setNav(t);
        }}
        onNewSupportLink={() => {
          setActiveSessionKey(null);
          setShowSupportModal(true);
        }}
        onToggleTheme={onToggleTheme}
      />

      {/* Multi-Tab Live Session Bar — shown ONLY on the Fleet Dashboard so it never covers the remote taskbar/clock */}
      {activeSessionKey === null && openSessions.length > 0 && (
        <div
          className="fixed right-3 z-[75] flex items-center gap-1 px-1.5 py-1 rounded-xl bg-[#0b0e14]/92 backdrop-blur-md border border-white/12 shadow-2xl max-w-[calc(100vw-24px)] overflow-x-auto k-no-scrollbar"
          style={{ bottom: 'calc(0.75rem + env(safe-area-inset-bottom, 0px))' }}
        >
          <button
            type="button"
            onClick={() => setActiveSessionKey(null)}
            className={`px-2.5 py-1 rounded-lg text-[11px] font-medium inline-flex items-center gap-1.5 shrink-0 transition ${
              activeSessionKey === null
                ? 'bg-orange-500 text-black'
                : 'text-slate-300 hover:bg-white/10'
            }`}
            title="Switch to Fleet Dashboard while keeping remote sessions alive"
          >
            <LayoutGrid className="w-3 h-3" />
            Fleet
          </button>
          {openSessions.map((tab) => {
            const isCurrent = tab.key === activeSessionKey;
            return (
              <div
                key={tab.key}
                className={`inline-flex items-center rounded-lg text-[11px] shrink-0 transition ${
                  isCurrent
                    ? 'bg-white/15 text-white border border-white/15'
                    : 'text-slate-300 hover:bg-white/10'
                }`}
              >
                <button
                  type="button"
                  onClick={() => setActiveSessionKey(tab.key)}
                  className="pl-2.5 pr-1.5 py-1 inline-flex items-center gap-1.5 max-w-[140px]"
                  title={`Focus ${tab.device.name}`}
                >
                  <span className="w-1.5 h-1.5 rounded-full bg-emerald-400 shrink-0" />
                  <span className="truncate font-medium">{tab.device.name}</span>
                  {tab.backgroundOnly && (
                    <span className="text-[9px] font-mono text-cyan-300">BG</span>
                  )}
                </button>
                <button
                  type="button"
                  onClick={() => closeSessionTab(tab.key)}
                  className="p-1 mr-0.5 rounded hover:bg-rose-500/30 text-slate-400 hover:text-rose-300"
                  title={`Disconnect ${tab.device.name}`}
                  aria-label={`Close ${tab.device.name}`}
                >
                  <X className="w-3 h-3" />
                </button>
              </div>
            );
          })}
        </div>
      )}

      {openSessions.map((sess) => {
        const isVisible = sess.key === activeSessionKey;
        return (
          <div key={sess.key} className={isVisible ? 'block' : 'hidden'}>
            <Suspense
              fallback={
                <div className="fixed inset-0 z-50 bg-[#090b0f] text-[#939cad] flex items-center justify-center gap-2.5 text-xs">
                  <span className="w-2 h-2 rounded-full bg-[var(--k-accent)] animate-pulse" />
                  Opening encrypted remote session…
                </div>
              }
            >
              <RemoteSessionView
                device={sess.device}
                username={username}
                allDevices={devices}
                isActive={isVisible}
                initialTab={sess.initialTab}
                initialMonitor={sess.initialMonitor}
                pairingCode={sess.pairingCode}
                backgroundOnly={sess.backgroundOnly}
                defaultCapabilities={policies?.default_capabilities}
                onReturnToFleet={() => setActiveSessionKey(null)}
                onSwitchToDesktop={() =>
                  setOpenSessions((prev) => {
                    const target = prev.find((s) => s.key === sess.key);
                    if (!target) return prev;
                    if (isThisPc(target.device)) {
                      showToast(
                        `Blocked: ${target.device.name} is this computer — remote desktop is disabled to prevent mirror loops.`
                      );
                      return prev;
                    }
                    const nextKey = `${target.device.device_id}-desktop`;
                    setActiveSessionKey(nextKey);
                    if (prev.some((s) => s.key === nextKey)) {
                      return prev.filter((s) => s.key !== sess.key);
                    }
                    return prev.map((s) =>
                      s.key === sess.key ? { ...s, key: nextKey, backgroundOnly: false } : s
                    );
                  })
                }
                onSwitchDevice={(nextDevice) => {
                  if (isThisPc(nextDevice)) {
                    showToast(
                      `Blocked: ${nextDevice.name} is this computer — cannot switch remote desktop to itself.`
                    );
                    return;
                  }
                  if (nextDevice.pairing_code_active) {
                    closeSessionTab(sess.key);
                    setActiveSessionKey(null);
                    setPairingInput('');
                    setPairingPrompt({ device: nextDevice });
                    return;
                  }
                  const nextKey = `${nextDevice.device_id}-desktop`;
                  setOpenSessions((prev) => {
                    if (prev.some((s) => s.key === nextKey)) {
                      // Target computer is already live in another tab — focus it without closing either session.
                      return prev;
                    }
                    // Replace current session so the old RemoteSessionView unmounts cleanly (never left hidden with a closed socket).
                    return prev.map((s) =>
                      s.key === sess.key
                        ? { key: nextKey, device: nextDevice, backgroundOnly: false }
                        : s
                    );
                  });
                  setActiveSessionKey(nextKey);
                }}
                onDeviceMetaUpdated={(deviceId, patch) => {
                  setDevices((prev) =>
                    prev.map((d) => (d.device_id === deviceId ? { ...d, ...patch } : d))
                  );
                  setOpenSessions((prev) =>
                    prev.map((s) =>
                      s.device.device_id === deviceId
                        ? { ...s, device: { ...s.device, ...patch } }
                        : s
                    )
                  );
                }}
                onExit={() => {
                  try {
                    sessionStorage.removeItem('kestrel_active_session_v1');
                  } catch {
                    // ignore
                  }
                  closeSessionTab(sess.key);
                  refreshDevices(false);
                }}
              />
            </Suspense>
          </div>
        );
      })}
    </div>
  );
};
