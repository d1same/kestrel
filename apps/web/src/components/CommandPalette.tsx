import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Command,
  Monitor,
  Terminal,
  FolderOpen,
  Power,
  Search,
  Settings,
  Download,
  ScrollText,
  LifeBuoy,
  Wrench,
  Sun,
  Moon,
  Plus,
  RotateCw,
  ShieldCheck,
} from 'lucide-react';
import { DeviceSummary } from '../lib/types';
import { isLocalComputer } from '../lib/devicePrefs';

export interface CommandPaletteItem {
  id: string;
  group: string;
  label: string;
  subtitle?: string;
  badge?: string;
  icon: React.ReactNode;
  action: () => void;
}

interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  devices: DeviceSummary[];
  theme: 'dark' | 'light';
  onConnectDevice: (
    device: DeviceSummary,
    opts?: { initialTab?: 'info' | 'files' | 'terminal'; backgroundOnly?: boolean }
  ) => void;
  onWakeDevice: (device: DeviceSummary) => void;
  onRebootDevice: (device: DeviceSummary) => void;
  onNavigate: (tab: 'devices' | 'rmm' | 'quick_support' | 'downloads' | 'audit' | 'settings') => void;
  onNewSupportLink: () => void;
  onToggleTheme: () => void;
}

export const CommandPalette: React.FC<CommandPaletteProps> = ({
  open,
  onClose,
  devices,
  theme,
  onConnectDevice,
  onWakeDevice,
  onRebootDevice,
  onNavigate,
  onNewSupportLink,
  onToggleTheme,
}) => {
  const [query, setQuery] = useState('');
  const [selectedIdx, setSelectedIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (open) {
      setQuery('');
      setSelectedIdx(0);
      setTimeout(() => inputRef.current?.focus(), 10);
    }
  }, [open]);

  const items = useMemo<CommandPaletteItem[]>(() => {
    const list: CommandPaletteItem[] = [];
    for (const d of devices) {
      if (d.online) {
        if (!isLocalComputer(d)) {
          list.push({
            id: `connect:${d.device_id}`,
            group: 'Devices',
            label: `Connect to ${d.name}`,
            subtitle: `${d.os} · ${d.connection_path}${d.group ? ` · ${d.group}` : ''}`,
            badge: 'Desktop',
            icon: <Monitor className="w-4 h-4 text-emerald-400" />,
            action: () => onConnectDevice(d),
          });
        }
        list.push({
          id: `term:${d.device_id}`,
          group: 'Devices',
          label: `Backstage Terminal — ${d.name}`,
          subtitle: 'Silent PTY shell without interrupting remote screen',
          badge: 'Backstage',
          icon: <Terminal className="w-4 h-4 text-cyan-400" />,
          action: () => onConnectDevice(d, { initialTab: 'terminal', backgroundOnly: true }),
        });
        list.push({
          id: `files:${d.device_id}`,
          group: 'Devices',
          label: `File Vault — ${d.name}`,
          subtitle: 'Browse & transfer encrypted files silently',
          badge: 'Files',
          icon: <FolderOpen className="w-4 h-4 text-amber-400" />,
          action: () => onConnectDevice(d, { initialTab: 'files', backgroundOnly: true }),
        });
        if (d.access_mode === 'permanent') {
          list.push({
            id: `reboot:${d.device_id}`,
            group: 'Maintenance',
            label: `Force Reboot ${d.name}`,
            subtitle: 'Out-of-band OS restart',
            badge: 'Reboot',
            icon: <RotateCw className="w-4 h-4 text-rose-400" />,
            action: () => onRebootDevice(d),
          });
        }
      } else {
        list.push({
          id: `wol:${d.device_id}`,
          group: 'Offline Devices',
          label: `Wake & Auto-Connect ${d.name}`,
          subtitle: 'Broadcast LAN Wake-on-LAN magic packet',
          badge: 'WoL',
          icon: <Power className="w-4 h-4 text-amber-400" />,
          action: () => onWakeDevice(d),
        });
      }
    }

    list.push(
      {
        id: 'act:support',
        group: 'Quick Actions',
        label: 'Create Quick Support Invite Link',
        subtitle: 'Generate time-limited /help/ link for friends or clients',
        icon: <Plus className="w-4 h-4 text-orange-400" />,
        action: onNewSupportLink,
      },
      {
        id: 'nav:devices',
        group: 'Navigation',
        label: 'Go to Fleet Dashboard',
        icon: <Monitor className="w-4 h-4 text-slate-400" />,
        action: () => onNavigate('devices'),
      },
      {
        id: 'nav:rmm',
        group: 'Navigation',
        label: 'Go to Fleet RMM & Patch Management',
        icon: <Wrench className="w-4 h-4 text-slate-400" />,
        action: () => onNavigate('rmm'),
      },
      {
        id: 'nav:quick_support',
        group: 'Navigation',
        label: 'Go to Quick Support Links',
        icon: <LifeBuoy className="w-4 h-4 text-slate-400" />,
        action: () => onNavigate('quick_support'),
      },
      {
        id: 'nav:downloads',
        group: 'Navigation',
        label: 'Go to Installers & Downloads',
        icon: <Download className="w-4 h-4 text-slate-400" />,
        action: () => onNavigate('downloads'),
      },
      {
        id: 'nav:audit',
        group: 'Navigation',
        label: 'Go to Tamper-Evident Activity Log',
        icon: <ScrollText className="w-4 h-4 text-slate-400" />,
        action: () => onNavigate('audit'),
      },
      {
        id: 'nav:settings',
        group: 'Navigation',
        label: 'Go to Settings, API Tokens & MCP',
        icon: <Settings className="w-4 h-4 text-slate-400" />,
        action: () => onNavigate('settings'),
      },
      {
        id: 'act:theme',
        group: 'Quick Actions',
        label: `Switch to ${theme === 'dark' ? 'Light' : 'Dark'} Theme`,
        icon: theme === 'dark' ? <Sun className="w-4 h-4 text-amber-400" /> : <Moon className="w-4 h-4 text-indigo-400" />,
        action: onToggleTheme,
      }
    );

    return list;
  }, [
    devices,
    theme,
    onConnectDevice,
    onWakeDevice,
    onRebootDevice,
    onNavigate,
    onNewSupportLink,
    onToggleTheme,
  ]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items.slice(0, 14);
    const terms = q.split(/\s+/);
    return items
      .filter((it) => {
        const hay = `${it.label} ${it.subtitle ?? ''} ${it.group} ${it.badge ?? ''}`.toLowerCase();
        return terms.every((t) => hay.includes(t));
      })
      .slice(0, 16);
  }, [items, query]);

  useEffect(() => {
    setSelectedIdx(0);
  }, [query]);

  if (!open) return null;

  return (
    <div
      className="fixed inset-0 z-[90] flex items-start justify-center pt-[12vh] bg-black/65 backdrop-blur-sm px-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="w-full max-w-xl k-modal rounded-xl overflow-hidden shadow-2xl border border-white/10">
        <div className="flex items-center gap-2.5 px-4 py-3 border-b border-[var(--k-border)]">
          <Search className="w-4 h-4 text-[var(--k-text-muted)] shrink-0" />
          <input
            ref={inputRef}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') {
                e.preventDefault();
                onClose();
              } else if (e.key === 'ArrowDown') {
                e.preventDefault();
                setSelectedIdx((i) => Math.min(filtered.length - 1, i + 1));
              } else if (e.key === 'ArrowUp') {
                e.preventDefault();
                setSelectedIdx((i) => Math.max(0, i - 1));
              } else if (e.key === 'Enter' && filtered[selectedIdx]) {
                e.preventDefault();
                const picked = filtered[selectedIdx];
                onClose();
                picked.action();
              }
            }}
            placeholder="Jump to device, backstage shell, RMM, or action…"
            className="w-full bg-transparent text-sm text-[var(--k-text)] placeholder:text-[var(--k-text-subtle)] focus:outline-none"
          />
          <kbd className="text-[10px] font-mono px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] text-[var(--k-text-muted)] border border-[var(--k-border)]">
            ESC
          </kbd>
        </div>

        <div className="max-h-[52vh] overflow-y-auto py-1.5">
          {filtered.length === 0 ? (
            <div className="px-4 py-8 text-center text-xs text-[var(--k-text-muted)]">
              No matching devices or actions for “{query}”
            </div>
          ) : (
            filtered.map((item, idx) => (
              <button
                key={item.id}
                onMouseEnter={() => setSelectedIdx(idx)}
                onClick={() => {
                  onClose();
                  item.action();
                }}
                className={`w-full flex items-center gap-3 px-4 py-2.5 text-left transition-colors ${
                  idx === selectedIdx
                    ? 'bg-orange-500/15 text-[var(--k-text)]'
                    : 'text-[var(--k-text-muted)] hover:bg-[var(--k-surface-2)]'
                }`}
              >
                <div className="shrink-0">{item.icon}</div>
                <div className="min-w-0 flex-1">
                  <div className="text-xs font-medium text-[var(--k-text)] truncate">{item.label}</div>
                  {item.subtitle && (
                    <div className="text-[11px] text-[var(--k-text-subtle)] truncate">{item.subtitle}</div>
                  )}
                </div>
                {item.badge && (
                  <span className="text-[10px] font-mono px-1.5 py-0.5 rounded bg-[var(--k-surface-2)] border border-[var(--k-border)] text-[var(--k-text-muted)]">
                    {item.badge}
                  </span>
                )}
              </button>
            ))
          )}
        </div>

        <div className="px-4 py-2 border-t border-[var(--k-border)] flex items-center justify-between text-[10px] text-[var(--k-text-subtle)]">
          <span className="flex items-center gap-1.5">
            <Command className="w-3 h-3" /> Quick Jump · ↑↓ Navigate · ↵ Run
          </span>
          <span className="flex items-center gap-1 text-emerald-400">
            <ShieldCheck className="w-3 h-3" /> E2EE Fleet Control
          </span>
        </div>
      </div>
    </div>
  );
};
