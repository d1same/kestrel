import React, { useEffect, useState } from 'react';
import { Download, ShieldCheck, Clock, Terminal, CheckCircle2, AlertTriangle, Copy, Check } from 'lucide-react';
import { api } from '../lib/api';
import { copyText } from '../lib/clipboard';
import { BrandingConfig } from '../lib/types';

interface PublicHelpPortalProps {
  token: string;
  branding?: BrandingConfig;
}

export const PublicHelpPortal: React.FC<PublicHelpPortalProps> = ({ token, branding }) => {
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
    <div
      className="min-h-screen bg-[var(--k-bg)] text-[var(--k-text)] flex items-center justify-center p-4"
      style={{
        backgroundImage:
          'radial-gradient(700px circle at 50% -10%, var(--k-accent-soft), transparent 60%)',
      }}
    >
      <div className="w-full max-w-md k-modal rounded-lg p-6">
        <div className="flex items-center justify-between mb-5 pb-4 border-b border-[var(--k-border)]">
          <div className="flex items-center gap-2.5">
            <img
              src={branding?.logo_data_url || '/icon-192.png'}
              alt={branding?.brand_name || 'Kestrel'}
              className="w-8 h-8 rounded-md object-contain"
            />
            <div>
              <h1 className="text-[15px] font-semibold tracking-tight">
                {branding?.brand_name ? `${branding.brand_name} Support` : 'Kestrel Quick Support'}
              </h1>
              <p className="text-xs text-[var(--k-text-muted)]">
                {branding?.tagline || 'End-to-end encrypted help session'}
              </p>
            </div>
          </div>
          <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-emerald-400">
            <ShieldCheck className="w-3.5 h-3.5" />
            E2EE
          </span>
        </div>

        {error ? (
          <div className="p-3.5 rounded-lg bg-red-500/10 border border-red-500/25 flex items-start gap-3 text-sm text-red-400">
            <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
            <div>
              <strong className="block text-xs font-semibold">Support Invite Unavailable</strong>
              <span className="text-xs opacity-90">{error}</span>
            </div>
          </div>
        ) : !info ? (
          <div className="py-12 text-center text-xs text-[var(--k-text-muted)]">
            Verifying encrypted invite…
          </div>
        ) : (
          <div className="space-y-5">
            <div className="flex items-center justify-between gap-2 pb-4 border-b border-[var(--k-border-subtle)]">
              <div>
                <div className="text-[11px] text-[var(--k-text-subtle)] uppercase tracking-wider">
                  Invite
                </div>
                <div className="text-sm font-semibold mt-0.5">{info.label}</div>
              </div>
              <div className="text-right text-xs text-[var(--k-text-muted)] flex items-center gap-1.5 tabular-nums">
                <Clock className="w-3.5 h-3.5" />
                Until {new Date(info.expires_at).toLocaleTimeString()}
              </div>
            </div>

            <div className="space-y-2">
              {info.windows_exe_ready ? (
                <>
                  <a
                    href={info.downloads.windows_cmd}
                    className="w-full py-2.5 px-4 rounded-md k-btn-primary font-medium text-sm flex items-center justify-center gap-2"
                  >
                    <Download className="w-4 h-4" />
                    Quick Support for Windows (.cmd)
                  </a>
                  <a
                    href={info.downloads.windows_exe}
                    className="w-full py-2 px-4 rounded-md k-btn-secondary text-xs font-medium flex items-center justify-center gap-2"
                  >
                    <Download className="w-3.5 h-3.5" />
                    Download kestrel-quicksupport.exe directly
                  </a>
                </>
              ) : (
                <a
                  href={info.downloads.windows_cmd}
                  className="w-full py-2.5 px-4 rounded-md k-btn-primary font-medium text-sm flex items-center justify-center gap-2"
                >
                  <Download className="w-4 h-4" />
                  Download for Windows
                </a>
              )}
              <div className="grid grid-cols-2 gap-2">
                <a
                  href={info.downloads.macos_sh}
                  className="py-2 px-3 rounded-md k-btn-secondary text-xs font-medium flex items-center justify-center gap-1.5"
                >
                  <Download className="w-3.5 h-3.5" />
                  macOS (.sh)
                </a>
                <a
                  href={info.downloads.linux_sh}
                  className="py-2 px-3 rounded-md k-btn-secondary text-xs font-medium flex items-center justify-center gap-1.5"
                >
                  <Terminal className="w-3.5 h-3.5" />
                  Linux (.sh)
                </a>
              </div>
            </div>

            <div className="pt-3 border-t border-[var(--k-border-subtle)] space-y-1.5 text-[11px]">
              <div className="text-[var(--k-text-subtle)] font-medium">
                Manual connection details
              </div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-[var(--k-text-muted)]">Server</span>
                <code className="font-mono truncate flex-1 text-right">{info.server_ws_url}</code>
                <button
                  type="button"
                  onClick={() => void doCopy('srv', info.server_ws_url)}
                  className="p-1 rounded k-btn-ghost"
                  aria-label="Copy server URL"
                >
                  {copied === 'srv' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                </button>
              </div>
              <div className="flex items-center justify-between gap-2">
                <span className="text-[var(--k-text-muted)]">Token</span>
                <code className="font-mono truncate flex-1 text-right">{info.token}</code>
                <button
                  type="button"
                  onClick={() => void doCopy('tok', info.token)}
                  className="p-1 rounded k-btn-ghost"
                  aria-label="Copy invite token"
                >
                  {copied === 'tok' ? <Check className="w-3 h-3 text-emerald-500" /> : <Copy className="w-3 h-3" />}
                </button>
              </div>
            </div>

            <div className="pt-3 border-t border-[var(--k-border-subtle)] space-y-1.5 text-xs text-[var(--k-text-muted)]">
              <div className="flex items-start gap-2">
                <CheckCircle2 className="w-3.5 h-3.5 text-emerald-500 shrink-0 mt-0.5" />
                <span>Nothing is installed — closes cleanly when finished.</span>
              </div>
              <div className="flex items-start gap-2">
                <CheckCircle2 className="w-3.5 h-3.5 text-emerald-500 shrink-0 mt-0.5" />
                <span>You can pause permissions or hit Disconnect anytime.</span>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
