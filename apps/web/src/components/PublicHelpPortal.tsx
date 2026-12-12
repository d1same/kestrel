import React, { useEffect, useState } from 'react';
import { Download, ShieldCheck, Clock, Terminal, CheckCircle2, AlertTriangle, Copy, Check } from 'lucide-react';
import { api } from '../lib/api';
import { copyText } from '../lib/clipboard';

interface PublicHelpPortalProps {
  token: string;
}

export const PublicHelpPortal: React.FC<PublicHelpPortalProps> = ({ token }) => {
  const [info, setInfo] = useState<Awaited<ReturnType<typeof api.publicSupportInfo>> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState<string | null>(null);

  const doCopy = async (id: string, val: string) => {
    if (await copyText(val)) {
      setCopied(id);
      setTimeout(() => setCopied(null), 1600);
    }
  };

  useEffect(() => {
    api
      .publicSupportInfo(token)
      .then(setInfo)
      .catch((e) => setError(e instanceof Error ? e.message : 'Invalid support link'));
  }, [token]);

  return (
    <div className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex items-center justify-center p-4">
      <div className="w-full max-w-lg bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-6 shadow-sm">
        <div className="flex items-center justify-between mb-5 pb-4 border-b border-[var(--k-border)]">
          <div className="flex items-center gap-2.5">
            <img src="/icon-192.png" alt="Kestrel" className="w-9 h-9 rounded-lg" />
            <div>
              <h1 className="text-base font-semibold">Kestrel Quick Support</h1>
              <p className="text-xs text-[var(--k-text-muted)]">Private End-to-End Encrypted Help</p>
            </div>
          </div>
          <span className="inline-flex items-center gap-1.5 text-xs font-medium px-2.5 py-0.5 rounded-md bg-emerald-500/10 text-emerald-500 border border-emerald-500/20">
            <ShieldCheck className="w-3.5 h-3.5" />
            E2EE
          </span>
        </div>

        {error ? (
          <div className="p-4 rounded-lg bg-red-500/10 border border-red-500/25 flex items-start gap-3 text-sm text-red-400">
            <AlertTriangle className="w-5 h-5 shrink-0 mt-0.5" />
            <div>
              <strong className="block">Support Invite Unavailable</strong>
              <span className="text-xs opacity-90">{error}</span>
            </div>
          </div>
        ) : !info ? (
          <div className="py-12 text-center text-sm text-[var(--k-text-muted)]">
            Verifying encrypted invite...
          </div>
        ) : (
          <div className="space-y-5">
            <div className="p-4 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)]">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <div className="text-[11px] text-[var(--k-text-muted)]">Session Invite</div>
                  <div className="text-sm font-semibold mt-0.5">{info.label}</div>
                </div>
                <div className="text-right text-xs text-[var(--k-text-muted)] flex items-center gap-1.5 tabular-nums">
                  <Clock className="w-3.5 h-3.5" />
                  Until {new Date(info.expires_at).toLocaleTimeString()}
                </div>
              </div>
              <div className="mt-3 flex flex-wrap gap-1.5 text-[11px]">
                <span className="px-2 py-0.5 rounded bg-[var(--k-surface-2)] text-[var(--k-text)] border border-[var(--k-border)]">
                  Quick One-Time Mode
                </span>
                {info.allow_permanent && (
                  <span className="px-2 py-0.5 rounded bg-emerald-500/10 text-emerald-500 border border-emerald-500/20">
                    Optional Permanent Mode Enabled
                  </span>
                )}
              </div>
            </div>

            <div className="space-y-2">
              {info.windows_exe_ready ? (
                <>
                  <a
                    href={info.downloads.windows_cmd}
                    className="w-full py-2.5 px-4 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-sm flex items-center justify-center gap-2 transition"
                  >
                    <Download className="w-4 h-4" />
                    Auto-Connect Quick Support for Windows (.cmd)
                  </a>
                  <a
                    href={info.downloads.windows_exe}
                    className="w-full py-2 px-4 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] border border-[var(--k-border)] text-xs font-medium flex items-center justify-center gap-2 transition"
                  >
                    <Download className="w-3.5 h-3.5" />
                    Or download kestrel-quicksupport.exe directly
                  </a>
                </>
              ) : (
                <a
                  href={info.downloads.windows_cmd}
                  className="w-full py-2.5 px-4 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-sm flex items-center justify-center gap-2 transition"
                >
                  <Download className="w-4 h-4" />
                  Download for Windows (Quick Helper Launcher)
                </a>
              )}
              <div className="grid grid-cols-2 gap-2">
                <a
                  href={info.downloads.macos_sh}
                  className="py-2 px-3 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium flex items-center justify-center gap-1.5 transition"
                >
                  <Download className="w-3.5 h-3.5" />
                  macOS Launcher
                </a>
                <a
                  href={info.downloads.linux_sh}
                  className="py-2 px-3 rounded-lg bg-[var(--k-bg)] hover:bg-[var(--k-surface-2)] border border-[var(--k-border)] text-xs font-medium flex items-center justify-center gap-1.5 transition"
                >
                  <Terminal className="w-3.5 h-3.5" />
                  Linux Launcher
                </a>
              </div>
            </div>

            <div className="p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-1.5 text-[11px]">
              <div className="text-[var(--k-text-muted)] font-medium">Manual connection details (if launching .exe directly):</div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-[var(--k-text-muted)]">Server:</span>
                <code className="font-mono truncate flex-1 text-right">{info.server_ws_url}</code>
                <button
                  type="button"
                  onClick={() => void doCopy('srv', info.server_ws_url)}
                  className="p-1 rounded hover:bg-[var(--k-surface-2)]"
                  aria-label="Copy server URL"
                >
                  {copied === 'srv' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                </button>
              </div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-[var(--k-text-muted)]">Token:</span>
                <code className="font-mono truncate flex-1 text-right">{info.token}</code>
                <button
                  type="button"
                  onClick={() => void doCopy('tok', info.token)}
                  className="p-1 rounded hover:bg-[var(--k-surface-2)]"
                  aria-label="Copy invite token"
                >
                  {copied === 'tok' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                </button>
              </div>
            </div>

            <div className="p-3.5 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] space-y-2 text-xs text-[var(--k-text-muted)]">
              <div className="flex items-start gap-2">
                <CheckCircle2 className="w-4 h-4 text-emerald-500 shrink-0 mt-0.5" />
                <span>Nothing is installed — closes cleanly when you finish.</span>
              </div>
              <div className="flex items-start gap-2">
                <CheckCircle2 className="w-4 h-4 text-emerald-500 shrink-0 mt-0.5" />
                <span>You can pause permissions or hit Disconnect anytime.</span>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
