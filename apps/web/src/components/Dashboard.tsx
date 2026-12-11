import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Monitor,
  Wrench,
  Activity,
  FileText,
  Puzzle,
  Settings,
  Search,
  ShieldCheck,
  Plus,
  Terminal,
  FolderOpen,
  Lock,
  Trash2,
  Power,
  QrCode,
  LogOut,
  Copy,
  Check,
  Radio,
  Laptop,
  Server,
} from 'lucide-react';
import { api, setAuthToken } from '../lib/api';
import { AuditLogEntry, DeviceSummary, SupportLinkRecord } from '../lib/types';
import { SupportLinkModal } from './SupportLinkModal';
import { RemoteSessionView } from './RemoteSessionView';

interface DashboardProps {
  username: string;
  ephemeral: boolean;
  pangolinDetected: boolean;
  enrollToken: string | null;
  serverVersion: string;
  onLogout: () => void;
}

type NavTab = 'devices' | 'quick_support' | 'audit' | 'plugins' | 'settings';
type OsFilter = 'all' | 'windows' | 'macos' | 'linux' | 'online';

export const Dashboard: React.FC<DashboardProps> = ({
  username,
  ephemeral,
  pangolinDetected,
  enrollToken,
  serverVersion,
  onLogout,
}) => {
  const [nav, setNav] = useState<NavTab>('devices');
  const [devices, setDevices] = useState<DeviceSummary[]>([]);
  const [supportLinks, setSupportLinks] = useState<SupportLinkRecord[]>([]);
  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [search, setSearch] = useState('');
  const [osFilter, setOsFilter] = useState<OsFilter>('all');
  const [showSupportModal, setShowSupportModal] = useState(false);
  const [copiedCmd, setCopiedCmd] = useState(false);

  // Active session state
  const [activeSession, setActiveSession] = useState<{
    device: DeviceSummary;
    initialTab?: 'files' | 'terminal' | 'tools' | 'chat';
    initialMonitor?: number;
    pairingCode?: string;
  } | null>(null);

  // Auto-open pop-out monitor session when launched via `/?popout=<deviceId>&monitor=<idx>`
  useEffect(() => {
    const params = new URLSearchParams(window.location.search);
    const popId = params.get('popout');
    const popMon = Number(params.get('monitor') || '0');
    if (popId && !activeSession && devices.length > 0) {
      const target = devices.find((d) => d.device_id === popId && d.online);
      if (target) {
        setActiveSession({ device: target, initialMonitor: Number.isNaN(popMon) ? 0 : popMon });
      }
    }
  }, [devices, activeSession]);

  // Pairing code prompt for Quick One-Time devices
  const [pairingPrompt, setPairingPrompt] = useState<{
    device: DeviceSummary;
    initialTab?: 'files' | 'terminal' | 'tools' | 'chat';
  } | null>(null);
  const [pairingInput, setPairingInput] = useState('');

  // QR Approver state (Settings)
  const [qrApproveInput, setQrApproveInput] = useState('');
  const [qrApproveResult, setQrApproveResult] = useState<string | null>(null);

  // WoL status toast
  const [toast, setToast] = useState<string | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);

  const showToast = (msg: string) => {
    setToast(msg);
    setTimeout(() => setToast(null), 3500);
  };

  // Cmd/Ctrl+K search shortcut
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        searchInputRef.current?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, []);

  // Poll fleet devices every 4s
  const refreshDevices = async () => {
    try {
      const list = await api.listDevices();
      setDevices(list);
    } catch {
      // ignore transient poll error
    }
  };

  useEffect(() => {
    refreshDevices();
    const t = window.setInterval(refreshDevices, 4000);
    return () => clearInterval(t);
  }, []);

  useEffect(() => {
    if (nav === 'quick_support') {
      api.listSupportLinks().then(setSupportLinks).catch(() => {});
    } else if (nav === 'audit') {
      api.listAuditLogs().then(setAuditLogs).catch(() => {});
    }
  }, [nav]);

  const filteredDevices = useMemo(() => {
    return devices.filter((d) => {
      if (osFilter === 'online' && !d.online) return false;
      if (osFilter !== 'all' && osFilter !== 'online' && d.os !== osFilter) return false;
      if (search.trim()) {
        const q = search.toLowerCase();
        return (
          d.name.toLowerCase().includes(q) ||
          d.device_id.toLowerCase().includes(q) ||
          d.os_version.toLowerCase().includes(q)
        );
      }
      return true;
    });
  }, [devices, osFilter, search]);

  const onlineCount = devices.filter((d) => d.online).length;

  const startConnect = (
    device: DeviceSummary,
    initialTab?: 'files' | 'terminal' | 'tools' | 'chat'
  ) => {
    if (!device.online) {
      showToast(`${device.name} is offline. Use Wake-on-LAN if it is on your home LAN.`);
      return;
    }
    if (device.pairing_code_active) {
      setPairingInput('');
      setPairingPrompt({ device, initialTab });
    } else {
      setActiveSession({ device, initialTab });
    }
  };

  const handleWol = async (device: DeviceSummary) => {
    const mac = device.telemetry?.mac_addresses?.[0] || window.prompt('Enter MAC address (e.g. AA:BB:CC:DD:EE:FF):');
    if (!mac) return;
    try {
      const res = await api.wakeDevice(device.device_id, mac);
      showToast(
        `Wake-on-LAN sent for ${device.name} (local=${res.local_broadcast_sent}, relays=${res.relays_notified})`
      );
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Wake-on-LAN failed');
    }
  };

  const handleRevokeDevice = async (device: DeviceSummary) => {
    if (!window.confirm(`Revoke and remove ${device.name} from your fleet?`)) return;
    try {
      await api.deleteDevice(device.device_id);
      await refreshDevices();
      showToast(`Revoked ${device.name}`);
    } catch (e) {
      showToast(e instanceof Error ? e.message : 'Failed to revoke device');
    }
  };

  const handleApproveQr = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!qrApproveInput.trim()) return;
    try {
      await api.approveQrChallenge(qrApproveInput.trim());
      setQrApproveResult('Approved! The public browser now has a RAM-only ephemeral session.');
      setQrApproveInput('');
    } catch (err) {
      setQrApproveResult(err instanceof Error ? err.message : 'Approval failed');
    }
  };

  const wsUrl = `${window.location.protocol === 'https:' ? 'wss:' : 'ws:'}//${window.location.host}/ws/agent`;
  const agentEnrollCmd = `kestrel-agent --server "${wsUrl}" --token "${enrollToken || '<ENROLL_TOKEN>'}"`;

  return (
    <div className="min-h-screen bg-[#0B0E14] text-slate-100 flex flex-col md:flex-row">
      {/* Left Slim Sidebar */}
      <aside className="w-full md:w-60 bg-[#0D1118] border-b md:border-b-0 md:border-r border-[#1F2937] flex flex-col shrink-0">
        <div className="p-4 flex items-center justify-between border-b border-[#1F2937]">
          <div className="flex items-center gap-2.5">
            <img src="/kestrel.svg" alt="Kestrel" className="w-8 h-8" />
            <span className="font-semibold text-base tracking-tight text-white">Kestrel</span>
          </div>
          <span className="text-[11px] font-mono px-2 py-0.5 rounded-md bg-[#131822] border border-[#1F2937] text-slate-400">
            v{serverVersion}
          </span>
        </div>

        <nav className="p-3 flex md:flex-col gap-1 overflow-x-auto md:overflow-visible flex-1">
          {(
            [
              { id: 'devices', label: 'Devices', icon: Monitor },
              { id: 'quick_support', label: 'Quick Support', icon: Wrench },
              { id: 'audit', label: 'Audit Logs', icon: FileText },
              { id: 'plugins', label: 'Plugins', icon: Puzzle },
              { id: 'settings', label: 'Settings', icon: Settings },
            ] as const
          ).map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              onClick={() => setNav(id)}
              className={`flex items-center gap-2.5 px-3 py-2 rounded-xl text-xs font-medium whitespace-nowrap transition ${
                nav === id
                  ? 'bg-[#131822] text-white border border-[#1F2937] shadow-sm'
                  : 'text-slate-400 hover:text-slate-200 hover:bg-[#131822]/50'
              }`}
            >
              <Icon className={`w-4 h-4 ${nav === id ? 'text-cyan-400' : ''}`} />
              {label}
            </button>
          ))}
        </nav>

        {/* Bottom Pangolin Zero-Port Status & User Bar */}
        <div className="p-3 border-t border-[#1F2937] space-y-2.5 hidden md:block">
          <div className="p-3 rounded-xl bg-[#131822] border border-[#1F2937]">
            <div className="flex items-center gap-2 text-xs font-medium text-emerald-400">
              <span className="w-2 h-2 rounded-full bg-emerald-400 animate-pulse" />
              Pangolin Tunnel:
            </div>
            <div className="text-[11px] text-slate-400 mt-0.5">
              {pangolinDetected ? 'Proxy Active' : 'Local Ready'} • 0 Ports Open
            </div>
          </div>

          <div className="flex items-center justify-between px-2 py-1 text-xs">
            <div className="flex items-center gap-2 min-w-0">
              <div className="w-6 h-6 rounded-full bg-cyan-500/20 border border-cyan-500/30 flex items-center justify-center text-[11px] font-semibold text-cyan-300 uppercase">
                {username.slice(0, 1)}
              </div>
              <div className="truncate">
                <div className="text-slate-200 font-medium truncate">{username}</div>
                {ephemeral && (
                  <div className="text-[10px] text-amber-400">Public PC • RAM-Only</div>
                )}
              </div>
            </div>
            <button
              onClick={async () => {
                await api.logout().catch(() => {});
                setAuthToken(null, true);
                onLogout();
              }}
              className="p-1.5 rounded-lg text-slate-400 hover:text-red-400 hover:bg-red-500/10"
              title="Lock & Sign Out"
            >
              <LogOut className="w-4 h-4" />
            </button>
          </div>
        </div>
      </aside>

      {/* Main Content */}
      <div className="flex-1 flex flex-col min-w-0">
        {/* Top Bar */}
        <header className="px-4 md:px-6 py-3.5 border-b border-[#1F2937] bg-[#0B0E14]/90 backdrop-blur sticky top-0 z-20 flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2.5 flex-1 min-w-[220px]">
            <div className="relative flex-1 max-w-xs">
              <Search className="w-3.5 h-3.5 text-slate-500 absolute left-3 top-1/2 -translate-y-1/2" />
              <input
                ref={searchInputRef}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="Search devices..."
                className="w-full pl-9 pr-14 py-1.5 rounded-xl bg-[#131822] border border-[#1F2937] text-xs text-white placeholder:text-slate-500 focus:outline-none focus:border-cyan-400/70"
              />
              <span className="absolute right-2.5 top-1/2 -translate-y-1/2 text-[10px] font-mono text-slate-500 px-1.5 py-0.5 rounded bg-[#0B0E14] border border-[#1F2937]">
                Ctrl+K
              </span>
            </div>

            {nav === 'devices' && (
              <div className="hidden lg:flex items-center gap-1 p-1 rounded-xl bg-[#131822] border border-[#1F2937] text-xs">
                {(['all', 'windows', 'macos', 'linux', 'online'] as const).map((f) => (
                  <button
                    key={f}
                    onClick={() => setOsFilter(f)}
                    className={`px-2.5 py-1 rounded-lg capitalize transition ${
                      osFilter === f
                        ? 'bg-[#1F2937] text-white font-medium'
                        : 'text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    {f === 'macos' ? 'macOS' : f}
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="flex items-center gap-2.5">
            <div className="hidden xl:inline-flex items-center gap-1.5 px-3 py-1.5 rounded-xl bg-emerald-500/10 border border-emerald-500/25 text-emerald-400 text-[11px] font-medium">
              <ShieldCheck className="w-3.5 h-3.5" />
              E2EE X25519 + AES-256-GCM • Verified
            </div>

            <button
              onClick={() => setShowSupportModal(true)}
              className="px-3.5 py-2 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] font-semibold text-xs flex items-center gap-1.5 shadow-lg shadow-cyan-500/15 transition"
            >
              <Plus className="w-4 h-4" />
              Create Support Link
            </button>
          </div>
        </header>

        {toast && (
          <div className="mx-6 mt-4 p-3 rounded-xl bg-cyan-500/10 border border-cyan-500/30 text-xs text-cyan-200">
            {toast}
          </div>
        )}

        {/* Page Body */}
        <main className="p-4 md:p-6 flex-1">
          {nav === 'devices' && (
            <div className="space-y-5">
              <div className="flex items-center justify-between">
                <div className="flex items-center gap-3">
                  <h1 className="text-lg font-semibold text-white">Fleet Devices</h1>
                  <span className="text-xs px-2.5 py-0.5 rounded-full bg-[#131822] border border-[#1F2937] text-slate-300">
                    {onlineCount} online
                  </span>
                </div>
                <button
                  onClick={refreshDevices}
                  className="text-xs text-slate-400 hover:text-cyan-300"
                >
                  Refresh
                </button>
              </div>

              {filteredDevices.length === 0 ? (
                <div className="p-8 rounded-2xl bg-[#131822] border border-[#1F2937] text-center space-y-4">
                  <Server className="w-10 h-10 text-cyan-400 mx-auto" />
                  <div>
                    <h2 className="text-base font-semibold text-white">No Devices Connected Yet</h2>
                    <p className="text-xs text-slate-400 mt-1 max-w-md mx-auto">
                      Start <code className="text-cyan-300">kestrel-agent</code> on your Windows, macOS, or Linux computer, or click <strong>+ Create Support Link</strong> to help a friend.
                    </p>
                  </div>
                  <div className="max-w-2xl mx-auto p-3 rounded-xl bg-[#0B0E14] border border-[#1F2937] flex items-center justify-between gap-2 text-left">
                    <code className="text-[11px] text-cyan-300 break-all">{agentEnrollCmd}</code>
                    <button
                      onClick={() => {
                        navigator.clipboard.writeText(agentEnrollCmd);
                        setCopiedCmd(true);
                        setTimeout(() => setCopiedCmd(false), 2000);
                      }}
                      className="p-2 rounded-lg bg-[#131822] border border-[#1F2937] text-slate-300 hover:text-white shrink-0"
                    >
                      {copiedCmd ? <Check className="w-4 h-4 text-emerald-400" /> : <Copy className="w-4 h-4" />}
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
                        className={`rounded-2xl bg-[#131822] border p-4 flex flex-col gap-3.5 transition ${
                          d.online
                            ? 'border-[#1F2937] hover:border-cyan-500/50'
                            : 'border-[#1F2937]/60 opacity-75'
                        }`}
                      >
                        <div className="flex items-start justify-between gap-2">
                          <div className="flex items-center gap-2 min-w-0">
                            <span className="font-semibold text-sm text-white truncate">
                              {d.name}
                            </span>
                            <span className="text-[10px] px-2 py-0.5 rounded-md bg-[#0B0E14] border border-[#1F2937] text-slate-400 capitalize shrink-0">
                              {d.os}
                            </span>
                            {d.access_mode === 'quick_one_time' && (
                              <span className="text-[10px] px-2 py-0.5 rounded-md bg-amber-500/15 border border-amber-500/30 text-amber-300 shrink-0">
                                Temporary
                              </span>
                            )}
                          </div>
                          <div className="flex items-center gap-1.5 shrink-0">
                            <Lock
                              className={`w-3.5 h-3.5 ${
                                d.online ? 'text-emerald-400' : 'text-slate-600'
                              }`}
                            />
                            <button
                              onClick={() => handleRevokeDevice(d)}
                              className="text-slate-500 hover:text-red-400"
                              title="Revoke Device"
                            >
                              <Trash2 className="w-3.5 h-3.5" />
                            </button>
                          </div>
                        </div>

                        {/* Live Miniature Desktop Preview */}
                        <div className="h-36 rounded-xl bg-[#0B0E14] border border-[#1F2937] overflow-hidden flex items-center justify-center relative">
                          {d.telemetry?.preview_jpeg_b64 ? (
                            <img
                              src={`data:image/jpeg;base64,${d.telemetry.preview_jpeg_b64}`}
                              alt={`${d.name} preview`}
                              className="w-full h-full object-cover"
                            />
                          ) : (
                            <div className="flex flex-col items-center gap-1.5 text-slate-600 text-xs">
                              <Laptop className="w-7 h-7" />
                              <span>{d.online ? 'Streaming preview...' : 'Offline'}</span>
                            </div>
                          )}
                          {d.pairing_code_active && (
                            <span className="absolute top-2 right-2 text-[10px] px-2 py-0.5 rounded bg-amber-500/90 text-[#0B0E14] font-semibold">
                              6-Digit Code Required
                            </span>
                          )}
                        </div>

                        {/* Telemetry & Connection Path */}
                        <div className="space-y-1.5">
                          <div className="flex items-center justify-between text-[11px]">
                            <span
                              className={`inline-flex items-center gap-1.5 px-2 py-0.5 rounded-full border ${
                                d.online
                                  ? 'bg-emerald-500/10 border-emerald-500/25 text-emerald-400'
                                  : 'bg-slate-800 border-slate-700 text-slate-400'
                              }`}
                            >
                              <Radio className="w-3 h-3" />
                              {d.online
                                ? `${d.latency_ms ?? 8} ms • ${d.connection_path}`
                                : 'Offline'}
                            </span>
                            <span className="font-mono text-[10px] text-slate-500">
                              {d.device_id}
                            </span>
                          </div>

                          <div className="flex items-center justify-between text-xs font-mono text-slate-400">
                            <span>
                              CPU <strong className="text-slate-200">{cpu.toFixed(0)}%</strong> • RAM{' '}
                              <strong className="text-slate-200">{ramPct}%</strong>
                            </span>
                            <div className="w-20 h-1.5 rounded-full bg-[#0B0E14] overflow-hidden">
                              <div
                                className="h-full bg-cyan-400 rounded-full"
                                style={{ width: `${Math.min(100, Math.max(8, cpu))}%` }}
                              />
                            </div>
                          </div>
                        </div>

                        {/* Action Buttons */}
                        <div className="grid grid-cols-3 gap-2 pt-1">
                          {d.online ? (
                            <>
                              <button
                                onClick={() => startConnect(d)}
                                className="py-2 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] font-semibold text-xs transition"
                              >
                                Connect
                              </button>
                              <button
                                onClick={() => startConnect(d, 'terminal')}
                                className="py-2 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-slate-200 text-xs font-medium flex items-center justify-center gap-1"
                              >
                                <Terminal className="w-3.5 h-3.5 text-cyan-400" />
                                Shell
                              </button>
                              <button
                                onClick={() => startConnect(d, 'files')}
                                className="py-2 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-slate-200 text-xs font-medium flex items-center justify-center gap-1"
                              >
                                <FolderOpen className="w-3.5 h-3.5 text-cyan-400" />
                                Files
                              </button>
                            </>
                          ) : (
                            <button
                              onClick={() => handleWol(d)}
                              className="col-span-3 py-2 rounded-xl bg-[#0B0E14] hover:bg-slate-800 border border-[#1F2937] text-cyan-300 text-xs font-medium flex items-center justify-center gap-1.5"
                            >
                              <Power className="w-3.5 h-3.5" />
                              Send Wake-on-LAN Magic Packet
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}

          {nav === 'quick_support' && (
            <div className="space-y-4">
              <div className="flex items-center justify-between">
                <div>
                  <h1 className="text-lg font-semibold text-white">Friends & Family Quick Support</h1>
                  <p className="text-xs text-slate-400">
                    Share a private link — they download one tiny helper and choose Quick One-Time or Permanent access.
                  </p>
                </div>
                <button
                  onClick={() => setShowSupportModal(true)}
                  className="px-3 py-2 rounded-xl bg-cyan-400 text-[#0B0E14] font-semibold text-xs"
                >
                  + New Invite Link
                </button>
              </div>

              <div className="space-y-2.5">
                {supportLinks.map((link) => {
                  const full = `${window.location.origin}/help/${link.token}`;
                  return (
                    <div
                      key={link.token}
                      className="p-4 rounded-2xl bg-[#131822] border border-[#1F2937] flex flex-wrap items-center justify-between gap-3"
                    >
                      <div>
                        <div className="font-semibold text-sm text-white">{link.label}</div>
                        <div className="text-xs font-mono text-cyan-300 mt-0.5">{full}</div>
                        <div className="text-[11px] text-slate-400 mt-1">
                          Expires {new Date(link.expires_at).toLocaleString()} • Used {link.used_count}× •{' '}
                          {link.allow_permanent ? 'Quick + Permanent Allowed' : 'Quick One-Time Only'}
                        </div>
                      </div>
                      <div className="flex items-center gap-2">
                        <button
                          onClick={() => {
                            navigator.clipboard.writeText(full);
                            showToast('Support link copied!');
                          }}
                          className="px-3 py-1.5 rounded-lg bg-[#0B0E14] border border-[#1F2937] text-xs text-slate-200 hover:text-white"
                        >
                          Copy URL
                        </button>
                        <button
                          onClick={async () => {
                            await api.deleteSupportLink(link.token);
                            setSupportLinks((prev) => prev.filter((l) => l.token !== link.token));
                          }}
                          className="p-1.5 rounded-lg bg-red-500/10 border border-red-500/25 text-red-400"
                        >
                          <Trash2 className="w-4 h-4" />
                        </button>
                      </div>
                    </div>
                  );
                })}
                {supportLinks.length === 0 && (
                  <div className="p-8 rounded-2xl bg-[#131822] border border-[#1F2937] text-center text-xs text-slate-400">
                    No active support invites yet. Click <strong>+ New Invite Link</strong> to generate one.
                  </div>
                )}
              </div>
            </div>
          )}

          {nav === 'audit' && (
            <div className="space-y-4">
              <h1 className="text-lg font-semibold text-white">Security Audit Logs</h1>
              <div className="rounded-2xl bg-[#131822] border border-[#1F2937] overflow-hidden">
                <table className="w-full text-left text-xs">
                  <thead className="bg-[#0D1118] border-b border-[#1F2937] text-slate-400">
                    <tr>
                      <th className="px-4 py-2.5">Timestamp</th>
                      <th className="px-4 py-2.5">Actor</th>
                      <th className="px-4 py-2.5">Event</th>
                      <th className="px-4 py-2.5">IP</th>
                      <th className="px-4 py-2.5">Details</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[#1F2937]/60">
                    {auditLogs.map((log) => (
                      <tr key={log.id} className="hover:bg-[#0B0E14]/40">
                        <td className="px-4 py-2.5 font-mono text-slate-400 whitespace-nowrap">
                          {new Date(log.timestamp).toLocaleString()}
                        </td>
                        <td className="px-4 py-2.5 font-medium text-white">{log.actor}</td>
                        <td className="px-4 py-2.5">
                          <span className="px-2 py-0.5 rounded bg-cyan-500/10 text-cyan-300 font-mono">
                            {log.event_type}
                          </span>
                        </td>
                        <td className="px-4 py-2.5 font-mono text-slate-400">{log.remote_ip || '-'}</td>
                        <td className="px-4 py-2.5 text-slate-300">{log.details}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}

          {nav === 'plugins' && (
            <div className="space-y-4">
              <div>
                <h1 className="text-lg font-semibold text-white">Modular Capability Channels & Plugins</h1>
                <p className="text-xs text-slate-400">
                  Every Kestrel capability runs over an isolated E2EE channel inside <code className="text-cyan-300">kestrel-proto</code>. Add new features without modifying networking or encryption.
                </p>
              </div>
              <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
                {[
                  { id: '0x01', name: 'Adaptive Screen Engine', status: 'Active', desc: 'Zero-bandwidth static frame deduplication, multi-monitor switching, quality presets.' },
                  { id: '0x02', name: 'Native Input & Touch Trackpad', status: 'Active', desc: 'Cross-platform Enigo injection + Android virtual trackpad & quick-key toolbar.' },
                  { id: '0x04', name: 'BLAKE3 Encrypted File Vault', status: 'Active', desc: 'Chunked resumable file upload/download with cryptographic integrity check.' },
                  { id: '0x05', name: 'Headless PTY Shell', status: 'Active', desc: 'Interactive PowerShell/Bash/Zsh terminal over E2EE with <100 KB bandwidth.' },
                  { id: '0x09', name: 'Encrypted Support Chat', status: 'Active', desc: 'Live encrypted chat between controller and Friends & Family Quick-Support window.' },
                  { id: '0x80', name: 'System Inspector Plugin', status: 'Active', desc: 'Built-in custom plugin channel fetching live remote process RAM/CPU metrics.' },
                ].map((p) => (
                  <div key={p.id} className="p-4 rounded-2xl bg-[#131822] border border-[#1F2937] space-y-2">
                    <div className="flex items-center justify-between">
                      <span className="font-mono text-[11px] px-2 py-0.5 rounded bg-[#0B0E14] text-cyan-400 border border-[#1F2937]">
                        CH {p.id}
                      </span>
                      <span className="text-[11px] text-emerald-400 font-medium flex items-center gap-1">
                        <Activity className="w-3 h-3" /> {p.status}
                      </span>
                    </div>
                    <div className="font-semibold text-sm text-white">{p.name}</div>
                    <p className="text-xs text-slate-400">{p.desc}</p>
                  </div>
                ))}
              </div>
            </div>
          )}

          {nav === 'settings' && (
            <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
              {/* Public-PC QR Approver */}
              <div className="p-5 rounded-2xl bg-[#131822] border border-[#1F2937] space-y-4">
                <div className="flex items-center gap-2.5">
                  <QrCode className="w-5 h-5 text-cyan-400" />
                  <div>
                    <h2 className="text-sm font-semibold text-white">Approve Public-PC QR Login</h2>
                    <p className="text-xs text-slate-400">
                      Sign into a public computer without typing your password. Paste the QR challenge ID shown on that screen.
                    </p>
                  </div>
                </div>
                <form onSubmit={handleApproveQr} className="flex gap-2">
                  <input
                    value={qrApproveInput}
                    onChange={(e) => setQrApproveInput(e.target.value)}
                    placeholder="qr_... or kestrel-qr:qr_..."
                    className="flex-1 px-3 py-2 rounded-xl bg-[#0B0E14] border border-[#1F2937] font-mono text-xs text-white focus:outline-none focus:border-cyan-400"
                  />
                  <button
                    type="submit"
                    className="px-4 py-2 rounded-xl bg-emerald-500 hover:bg-emerald-400 text-[#0B0E14] font-semibold text-xs"
                  >
                    Approve
                  </button>
                </form>
                {qrApproveResult && (
                  <div className="p-3 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-xs text-cyan-300">
                    {qrApproveResult}
                  </div>
                )}
              </div>

              {/* Permanent Device Enrollment */}
              <div className="p-5 rounded-2xl bg-[#131822] border border-[#1F2937] space-y-4">
                <div className="flex items-center gap-2.5">
                  <Server className="w-5 h-5 text-cyan-400" />
                  <div>
                    <h2 className="text-sm font-semibold text-white">Enroll Permanent Device (Win / Mac / Linux)</h2>
                    <p className="text-xs text-slate-400">
                      Runs completely outbound over port 443 through Pangolin — zero open ports on your router.
                    </p>
                  </div>
                </div>
                <div className="p-3 rounded-xl bg-[#0B0E14] border border-[#1F2937] font-mono text-[11px] text-cyan-300 break-all">
                  {agentEnrollCmd}
                </div>
                <button
                  onClick={() => {
                    navigator.clipboard.writeText(agentEnrollCmd);
                    showToast('Enrollment command copied!');
                  }}
                  className="px-3.5 py-2 rounded-xl bg-cyan-400 text-[#0B0E14] font-semibold text-xs inline-flex items-center gap-1.5"
                >
                  <Copy className="w-3.5 h-3.5" />
                  Copy Enrollment Command
                </button>
              </div>
            </div>
          )}
        </main>
      </div>

      {/* Create Support Link Modal */}
      {showSupportModal && (
        <SupportLinkModal
          onClose={() => setShowSupportModal(false)}
          onCreated={(rec) => setSupportLinks((prev) => [rec, ...prev])}
        />
      )}

      {/* 6-Digit Pairing Code Prompt for Quick One-Time Friends & Family Devices */}
      {pairingPrompt && (
        <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="w-full max-w-sm bg-[#131822] border border-[#1F2937] rounded-2xl p-6 space-y-4">
            <h2 className="text-base font-semibold text-white">
              Enter 6-Digit Code for {pairingPrompt.device.name}
            </h2>
            <p className="text-xs text-slate-400">
              Ask your friend for the one-time 6-digit code displayed in their Kestrel Quick Support window.
            </p>
            <input
              type="text"
              value={pairingInput}
              onChange={(e) => setPairingInput(e.target.value)}
              placeholder="849 217"
              autoFocus
              className="w-full px-4 py-3 text-center text-2xl font-mono tracking-widest rounded-xl bg-[#0B0E14] border border-[#1F2937] text-white focus:outline-none focus:border-cyan-400"
            />
            <div className="flex gap-2">
              <button
                onClick={() => setPairingPrompt(null)}
                className="flex-1 py-2 rounded-xl bg-slate-800 text-slate-300 text-xs font-medium"
              >
                Cancel
              </button>
              <button
                onClick={() => {
                  setActiveSession({
                    device: pairingPrompt.device,
                    initialTab: pairingPrompt.initialTab,
                    pairingCode: pairingInput.replace(/\s+/g, ''),
                  });
                  setPairingPrompt(null);
                }}
                className="flex-1 py-2 rounded-xl bg-cyan-400 text-[#0B0E14] text-xs font-semibold"
              >
                Connect E2EE
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Active Remote Desktop Session Overlay */}
      {activeSession && (
        <RemoteSessionView
          device={activeSession.device}
          username={username}
          initialTab={activeSession.initialTab}
          initialMonitor={activeSession.initialMonitor}
          pairingCode={activeSession.pairingCode}
          onExit={() => {
            setActiveSession(null);
            refreshDevices();
          }}
        />
      )}
    </div>
  );
};
