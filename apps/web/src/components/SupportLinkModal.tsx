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
      className="fixed inset-0 z-50 bg-black/65 backdrop-blur-xs flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="support-modal-title"
        className="w-full max-w-md bg-[var(--k-surface)] border border-[var(--k-border)] rounded-xl p-5 shadow-xl"
      >
        <div className="flex items-center justify-between mb-4 pb-3 border-b border-[var(--k-border)]">
          <div className="flex items-center gap-2.5">
            <div className="w-8 h-8 rounded-lg bg-[var(--k-surface-2)] border border-[var(--k-border)] flex items-center justify-center text-[var(--k-text)]">
              <Link2 className="w-4 h-4" />
            </div>
            <div>
              <h2 id="support-modal-title" className="text-sm font-semibold text-[var(--k-text)]">
                Create Support Link
              </h2>
              <p className="text-xs text-[var(--k-text-muted)]">
                Single-file zero-install help for friends & family
              </p>
            </div>
          </div>
          <button
            onClick={onClose}
            aria-label="Close modal"
            title="Close (Esc)"
            className="p-1.5 rounded-lg text-[var(--k-text-muted)] hover:text-[var(--k-text)] hover:bg-[var(--k-surface-2)]"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {error && (
          <div className="mb-3 p-2.5 rounded-lg bg-red-500/10 border border-red-500/25 text-xs text-red-400">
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
                placeholder="e.g. Mom's Laptop Help"
                autoFocus
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-sm text-[var(--k-text)] placeholder:text-[var(--k-text-subtle)] focus:outline-none focus:border-[var(--k-text-muted)]"
              />
            </div>

            <div>
              <label className="block text-xs font-medium text-[var(--k-text-muted)] mb-1">
                Link Expiration
              </label>
              <select
                value={expiresMins}
                onChange={(e) => setExpiresMins(Number(e.target.value))}
                className="w-full px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] text-sm text-[var(--k-text)] focus:outline-none focus:border-[var(--k-text-muted)]"
              >
                <option value={15}>15 minutes</option>
                <option value={60}>1 hour (Recommended)</option>
                <option value={240}>4 hours</option>
                <option value={1440}>24 hours</option>
              </select>
            </div>

            <label className="flex items-start gap-2.5 p-3 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] cursor-pointer">
              <input
                type="checkbox"
                checked={allowPermanent}
                onChange={(e) => setAllowPermanent(e.target.checked)}
                className="mt-0.5 accent-emerald-500"
              />
              <div className="text-xs leading-snug">
                <span className="font-medium text-[var(--k-text)] block">
                  Allow Optional Permanent Access
                </span>
                <span className="text-[var(--k-text-muted)] text-[11px]">
                  Off by default (one-time access only). Enable if you may want to enroll their PC for unattended help.
                </span>
              </div>
            </label>

            <button
              type="submit"
              disabled={loading}
              className="w-full py-2.5 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-sm transition"
            >
              {loading ? 'Generating...' : 'Generate Private Invite Link'}
            </button>
          </form>
        ) : (
          <div className="space-y-4">
            <div className="p-3 rounded-lg bg-emerald-500/10 border border-emerald-500/20 flex items-center gap-2 text-xs text-emerald-500">
              <Shield className="w-4 h-4 shrink-0" />
              <span>Private E2EE invite ready to share.</span>
            </div>

            <div className="flex items-center gap-2">
              <input
                type="text"
                readOnly
                value={shareUrl}
                className="flex-1 px-3 py-2 rounded-lg bg-[var(--k-bg)] border border-[var(--k-border)] font-mono text-xs text-[var(--k-text)]"
              />
              <button
                onClick={handleCopy}
                className="px-3 py-2 rounded-lg bg-[var(--k-accent-bg)] hover:bg-[var(--k-accent-hover)] text-[var(--k-accent-fg)] font-medium text-xs flex items-center gap-1.5 shrink-0"
              >
                {copied ? <Check className="w-3.5 h-3.5" /> : <Copy className="w-3.5 h-3.5" />}
                {copied ? 'Copied' : 'Copy'}
              </button>
            </div>

            <p className="text-xs text-[var(--k-text-muted)] leading-relaxed">
              Once they run the downloaded helper, their machine appears live in your <strong>Devices</strong> tab. In One-Time mode, they read you their 6-digit pairing code.
            </p>

            <button
              onClick={onClose}
              className="w-full py-2 rounded-lg bg-[var(--k-surface-2)] hover:bg-[var(--k-border)] text-[var(--k-text)] text-xs font-medium"
            >
              Done
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
