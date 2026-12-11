import React, { useEffect, useState } from 'react';
import { Download, ShieldCheck, Clock, Terminal, CheckCircle2, AlertTriangle } from 'lucide-react';
import { api } from '../lib/api';

interface PublicHelpPortalProps {
  token: string;
}

export const PublicHelpPortal: React.FC<PublicHelpPortalProps> = ({ token }) => {
  const [info, setInfo] = useState<Awaited<ReturnType<typeof api.publicSupportInfo>> | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api
      .publicSupportInfo(token)
      .then(setInfo)
      .catch((e) => setError(e instanceof Error ? e.message : 'Invalid support link'));
  }, [token]);

  return (
    <div className="min-h-screen bg-[#0B0E14] flex items-center justify-center p-4">
      <div className="w-full max-w-lg bg-[#131822] border border-[#1F2937] rounded-2xl p-7 shadow-2xl">
        <div className="flex items-center justify-between mb-6">
          <div className="flex items-center gap-3">
            <img src="/kestrel.svg" alt="Kestrel" className="w-10 h-10" />
            <div>
              <h1 className="text-lg font-semibold text-white">Kestrel Quick Support</h1>
              <p className="text-xs text-slate-400">Safe, Private Remote Assistance</p>
            </div>
          </div>
          <span className="inline-flex items-center gap-1.5 text-xs font-medium px-2.5 py-1 rounded-full bg-emerald-500/10 text-emerald-400 border border-emerald-500/25">
            <ShieldCheck className="w-3.5 h-3.5" />
            End-to-End Encrypted
          </span>
        </div>

        {error ? (
          <div className="p-4 rounded-xl bg-red-500/10 border border-red-500/30 flex items-start gap-3 text-sm text-red-200">
            <AlertTriangle className="w-5 h-5 text-red-400 shrink-0 mt-0.5" />
            <div>
              <strong className="block">Support Invite Unavailable</strong>
              <span className="text-xs text-red-300/80">{error}</span>
            </div>
          </div>
        ) : !info ? (
          <div className="py-12 text-center text-sm text-slate-400">Verifying encrypted invite...</div>
        ) : (
          <div className="space-y-5">
            <div className="p-4 rounded-xl bg-[#0B0E14] border border-[#1F2937]">
              <div className="flex items-center justify-between">
                <div>
                  <div className="text-xs text-slate-400">Invited Session</div>
                  <div className="text-base font-semibold text-white mt-0.5">{info.label}</div>
                </div>
                <div className="text-right text-xs text-slate-400 flex items-center gap-1.5">
                  <Clock className="w-3.5 h-3.5 text-cyan-400" />
                  Valid until {new Date(info.expires_at).toLocaleTimeString()}
                </div>
              </div>
              <div className="mt-3 flex flex-wrap gap-2 text-[11px]">
                <span className="px-2 py-0.5 rounded bg-cyan-500/10 text-cyan-300 border border-cyan-500/20">
                  Quick One-Time Mode Supported
                </span>
                {info.allow_permanent && (
                  <span className="px-2 py-0.5 rounded bg-emerald-500/10 text-emerald-300 border border-emerald-500/20">
                    Optional Permanent Access Allowed
                  </span>
                )}
              </div>
            </div>

            <div className="space-y-2.5">
              <a
                href={info.downloads.windows_cmd}
                className="w-full py-3 px-4 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] font-semibold text-sm flex items-center justify-center gap-2 transition"
              >
                <Download className="w-4 h-4" />
                Download for Windows (One-Click Quick Helper)
              </a>
              <div className="grid grid-cols-2 gap-2.5">
                <a
                  href={info.downloads.macos_sh}
                  className="py-2.5 px-3 rounded-xl bg-[#0B0E14] hover:bg-slate-800/70 border border-[#1F2937] text-slate-200 text-xs font-medium flex items-center justify-center gap-2 transition"
                >
                  <Download className="w-3.5 h-3.5 text-cyan-400" />
                  macOS Launcher
                </a>
                <a
                  href={info.downloads.linux_sh}
                  className="py-2.5 px-3 rounded-xl bg-[#0B0E14] hover:bg-slate-800/70 border border-[#1F2937] text-slate-200 text-xs font-medium flex items-center justify-center gap-2 transition"
                >
                  <Terminal className="w-3.5 h-3.5 text-cyan-400" />
                  Linux Launcher
                </a>
              </div>
            </div>

            <div className="p-4 rounded-xl bg-[#0B0E14] border border-[#1F2937] space-y-2 text-xs text-slate-300">
              <div className="font-semibold text-white mb-1">How it stays 100% safe for you:</div>
              <div className="flex items-start gap-2">
                <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0 mt-0.5" />
                <span>
                  <strong>Quick One-Time Mode:</strong> No installation required. Share your 6-digit code, toggle permissions live, and click the red <em>Disconnect & Revoke</em> button anytime.
                </span>
              </div>
              <div className="flex items-start gap-2">
                <CheckCircle2 className="w-4 h-4 text-emerald-400 shrink-0 mt-0.5" />
                <span>
                  <strong>Zero Third-Party Clouds:</strong> Connects directly to your helper&apos;s private encrypted server with end-to-end encryption.
                </span>
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
