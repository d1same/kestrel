import React, { useEffect, useState } from 'react';
import { X, Link2, Copy, Check, Shield } from 'lucide-react';
import { api } from '../lib/api';
import { buildPublicBaseUrl, copyText } from '../lib/clipboard';
import { SupportLinkRecord } from '../lib/types';

interface SupportLinkModalProps {
  publicUrl?: string | null;
  onClose: () => void;
  onCreated: (rec: SupportLinkRecord) => void;
}

export const SupportLinkModal: React.FC<SupportLinkModalProps> = ({
  publicUrl,
  onClose,
  onCreated,
}) => {
  const [label, setLabel] = useState('');
  const [allowPermanent, setAllowPermanent] = useState(false);
  const [expiresMins, setExpiresMins] = useState(60);
  const [created, setCreated] = useState<SupportLinkRecord | null>(null);
  const [copied, setCopied] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const shareUrl = created ? `${buildPublicBaseUrl(publicUrl)}/help/${created.token}` : '';

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoading(true);
    setError(null);
    try {
      const rec = await api.createSupportLink(
        label.trim() || 'Quick Support Session',
        allowPermanent,
        expiresMins
      );
      setCreated(rec);
      onCreated(rec);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to create support link');
    } finally {
      setLoading(false);
    }
  };

  const handleCopy = async () => {
    const ok = await copyText(shareUrl);
    if (ok) {
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 bg-black/70 backdrop-blur-[2px] flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="support-modal-title"
        className="w-full max-w-md k-modal rounded-lg p-5"
      >
        <div className="flex items-center justify-between mb-4 pb-3 border-b border-[var(--k-border)]">
          <div className="flex items-center gap-2.5">
            <Link2 className="w-4 h-4 text-[var(--k-accent)] shrink-0" />
            <div>
              <h2 id="support-modal-title" className="text-sm font-semibold text-[var(--k-text)]">
                Create Support Link
              </h2>
              <p className="text-xs text-[var(--k-text-muted)]">
                One-time zero-install remote help invite
              </p>
            </div>
          </div>
          <button
            onClick={onClose}
            aria-label="Close modal"
            title="Close (Esc)"
            className="p-1.5 rounded-md k-btn-ghost"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {error && (
          <div className="mb-3 px-3 py-2 rounded-md bg-red-500/10 border border-red-500/25 text-xs text-red-400">
            {error}
          </div>
        )}

        {!created ? (
          <form onSubmit={handleCreate} className="space-y-4">
            <div>
              <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                Session Label
              </label>
              <input
                type="text"
                value={label}
                onChange={(e) => setLabel(e.target.value)}
                placeholder="e.g. Laptop Support"
                autoFocus
                className="w-full px-3 py-2 rounded-md k-input text-sm"
              />
            </div>

            <div>
              <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                Expiration
              </label>
              <select
                value={expiresMins}
                onChange={(e) => setExpiresMins(Number(e.target.value))}
                className="w-full px-3 py-2 rounded-md k-input text-sm"
              >
                <option value={15}>15 minutes</option>
                <option value={60}>1 hour (Recommended)</option>
                <option value={240}>4 hours</option>
                <option value={1440}>24 hours</option>
              </select>
            </div>

            <label className="flex items-start gap-2.5 pt-1 cursor-pointer">
              <input
                type="checkbox"
                checked={allowPermanent}
                onChange={(e) => setAllowPermanent(e.target.checked)}
                className="mt-0.5 accent-[var(--k-accent)]"
              />
              <div className="text-xs leading-snug">
                <span className="font-medium text-[var(--k-text)] block">
                  Allow optional permanent enrollment
                </span>
                <span className="text-[var(--k-text-muted)] text-[11px]">
                  Off by default (one-time access only).
                </span>
              </div>
            </label>

            <button
              type="submit"
              disabled={loading}
              className="w-full py-2.5 rounded-md k-btn-primary font-medium text-sm"
            >
              {loading ? 'Generating…' : 'Generate Invite Link'}
            </button>
          </form>
        ) : (
          <div className="space-y-4">
            <div className="flex items-center gap-2 text-xs text-emerald-400">
              <Shield className="w-4 h-4 shrink-0" />
              <span>Encrypted invite link ready to share.</span>
            </div>

            <div className="flex items-center gap-2">
              <input
                type="text"
                readOnly
                value={shareUrl}
                className="flex-1 px-3 py-2 rounded-md k-input font-mono text-xs"
              />
              <button
                onClick={handleCopy}
                className="px-3 py-2 rounded-md k-btn-primary font-medium text-xs flex items-center gap-1.5 shrink-0"
              >
                {copied ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
                {copied ? 'Copied' : 'Copy'}
              </button>
            </div>

            <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">
              Once they open the helper, their machine appears live under <strong>Devices</strong>. In one-time mode, ask them for their 6-digit code.
            </p>

            <button
              onClick={onClose}
              className="w-full py-2 rounded-md k-btn-secondary text-xs font-medium"
            >
              Done
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
