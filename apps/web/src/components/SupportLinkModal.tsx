import React, { useState } from 'react';
import { X, Link2, Copy, Check, Shield } from 'lucide-react';
import { api } from '../lib/api';
import { SupportLinkRecord } from '../lib/types';

interface SupportLinkModalProps {
  onClose: () => void;
  onCreated: (rec: SupportLinkRecord) => void;
}

export const SupportLinkModal: React.FC<SupportLinkModalProps> = ({ onClose, onCreated }) => {
  const [label, setLabel] = useState('Mom Laptop Quick Help');
  const [allowPermanent, setAllowPermanent] = useState(true);
  const [expiresMins, setExpiresMins] = useState(60);
  const [created, setCreated] = useState<SupportLinkRecord | null>(null);
  const [copied, setCopied] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const shareUrl = created ? `${window.location.origin}/help/${created.token}` : '';

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    try {
      const rec = await api.createSupportLink(label, allowPermanent, expiresMins);
      setCreated(rec);
      onCreated(rec);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to create support link');
    } finally {
      setLoading(false);
    }
  };

  const handleCopy = async () => {
    await navigator.clipboard.writeText(shareUrl);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  return (
    <div className="fixed inset-0 z-50 bg-black/70 backdrop-blur-sm flex items-center justify-center p-4">
      <div className="w-full max-w-md bg-[#131822] border border-[#1F2937] rounded-2xl p-6 shadow-2xl">
        <div className="flex items-center justify-between mb-4">
          <div className="flex items-center gap-2.5">
            <div className="w-8 h-8 rounded-lg bg-cyan-500/15 border border-cyan-500/30 flex items-center justify-center text-cyan-300">
              <Link2 className="w-4 h-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-white">Create Support Link</h2>
              <p className="text-xs text-slate-400">One small file for friends & family</p>
            </div>
          </div>
          <button
            onClick={onClose}
            className="p-1.5 rounded-lg text-slate-400 hover:text-white hover:bg-slate-800"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {error && (
          <div className="mb-3 p-2.5 rounded-lg bg-red-500/10 border border-red-500/30 text-xs text-red-300">
            {error}
          </div>
        )}

        {!created ? (
          <form onSubmit={handleCreate} className="space-y-4">
            <div>
              <label className="block text-xs font-medium text-slate-300 mb-1.5">Session Label</label>
              <input
                type="text"
                value={label}
                onChange={(e) => setLabel(e.target.value)}
                required
                className="w-full px-3 py-2 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-sm text-white focus:outline-none focus:border-cyan-400"
              />
            </div>

            <div>
              <label className="block text-xs font-medium text-slate-300 mb-1.5">Link Expiration</label>
              <select
                value={expiresMins}
                onChange={(e) => setExpiresMins(Number(e.target.value))}
                className="w-full px-3 py-2 rounded-xl bg-[#0B0E14] border border-[#1F2937] text-sm text-white focus:outline-none focus:border-cyan-400"
              >
                <option value={15}>15 minutes</option>
                <option value={60}>1 hour (Recommended)</option>
                <option value={240}>4 hours</option>
                <option value={1440}>24 hours</option>
              </select>
            </div>

            <label className="flex items-start gap-2.5 p-3 rounded-xl bg-[#0B0E14] border border-[#1F2937] cursor-pointer">
              <input
                type="checkbox"
                checked={allowPermanent}
                onChange={(e) => setAllowPermanent(e.target.checked)}
                className="mt-0.5 accent-cyan-400"
              />
              <div className="text-xs">
                <span className="font-medium text-slate-200 block">Allow Optional Permanent Access</span>
                <span className="text-slate-400">
                  Lets them switch from Quick One-Time mode to Permanent Unattended access if they consent.
                </span>
              </div>
            </label>

            <button
              type="submit"
              disabled={loading}
              className="w-full py-2.5 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] font-semibold text-sm transition"
            >
              {loading ? 'Generating...' : 'Generate Private Invite Link'}
            </button>
          </form>
        ) : (
          <div className="space-y-4">
            <div className="p-3.5 rounded-xl bg-emerald-500/10 border border-emerald-500/25 flex items-center gap-2.5 text-xs text-emerald-300">
              <Shield className="w-4 h-4 shrink-0" />
              <span>Private E2EE invite ready! Send this URL to your friend or family member.</span>
            </div>

            <div className="flex items-center gap-2">
              <input
                type="text"
                readOnly
                value={shareUrl}
                className="flex-1 px-3 py-2 rounded-xl bg-[#0B0E14] border border-[#1F2937] font-mono text-xs text-cyan-300"
              />
              <button
                onClick={handleCopy}
                className="px-3.5 py-2 rounded-xl bg-cyan-400 hover:bg-cyan-300 text-[#0B0E14] font-semibold text-xs flex items-center gap-1.5"
              >
                {copied ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
                {copied ? 'Copied' : 'Copy'}
              </button>
            </div>

            <div className="text-xs text-slate-400">
              When they launch the helper, their device will appear live in your Fleet Dashboard. If they choose <strong>Quick One-Time</strong>, they&apos;ll read you their 6-digit code.
            </div>

            <button
              onClick={onClose}
              className="w-full py-2 rounded-xl bg-slate-800 hover:bg-slate-700 text-slate-200 text-xs font-medium"
            >
              Done
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
