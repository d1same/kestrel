import React, { useEffect, useState } from 'react';
import { Palette, Plus, Save, Trash2, Upload, Users } from 'lucide-react';
import { api } from '../../lib/api';
import { BrandingConfig, UserAccountRecord, UserRole } from '../../lib/types';

interface TeamAndBrandingSectionProps {
  currentUsername: string;
  onBrandingUpdated?: (cfg: BrandingConfig) => void;
  onToast: (msg: string) => void;
}

export const TeamAndBrandingSection: React.FC<TeamAndBrandingSectionProps> = ({
  currentUsername,
  onBrandingUpdated,
  onToast,
}) => {
  // Multi-user RBAC
  const [users, setUsers] = useState<UserAccountRecord[]>([]);
  const [newUsername, setNewUsername] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [newRole, setNewRole] = useState<UserRole>('technician');
  const [newGroups, setNewGroups] = useState('');

  // White-label branding
  const [branding, setBranding] = useState<BrandingConfig>({
    brand_name: 'Kestrel',
    tagline: 'Zero-Port E2EE Remote Desktop & RMM',
    accent_color: '#f97316',
    logo_data_url: null,
  });
  const [savingBrand, setSavingBrand] = useState(false);

  const loadAll = async () => {
    try {
      const [u, b] = await Promise.all([api.listUsers(), api.getPublicBranding()]);
      setUsers(u);
      setBranding(b);
    } catch {
      // ignore if non-admin
    }
  };

  useEffect(() => {
    loadAll();
  }, []);

  const handleCreateUser = async (e: React.FormEvent) => {
    e.preventDefault();
    try {
      const allowed_groups = newGroups
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      await api.createUser({
        username: newUsername.trim(),
        password: newPassword,
        role: newRole,
        allowed_groups,
      });
      setNewUsername('');
      setNewPassword('');
      setNewGroups('');
      onToast(`Created ${newRole} account "${newUsername.trim()}"`);
      await loadAll();
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to create user');
    }
  };

  const handleRoleChange = async (u: UserAccountRecord, role: UserRole) => {
    try {
      await api.updateUser(u.username, { role, allowed_groups: u.allowed_groups });
      setUsers((prev) => prev.map((x) => (x.username === u.username ? { ...x, role } : x)));
      onToast(`Updated ${u.username} to ${role}`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to update role');
    }
  };

  const handleDeleteUser = async (username: string) => {
    try {
      await api.deleteUser(username);
      setUsers((prev) => prev.filter((u) => u.username !== username));
      onToast(`Removed user "${username}"`);
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to delete user');
    }
  };

  const handleLogoFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    if (!['image/png', 'image/jpeg', 'image/webp'].includes(file.type)) {
      onToast('Logo must be PNG, JPEG, or WebP');
      return;
    }
    if (file.size > 250 * 1024) {
      onToast('Logo must be under 250 KB');
      return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result === 'string') {
        setBranding((prev) => ({ ...prev, logo_data_url: reader.result as string }));
      }
    };
    reader.readAsDataURL(file);
  };

  const handleSaveBranding = async (e: React.FormEvent) => {
    e.preventDefault();
    setSavingBrand(true);
    try {
      const saved = await api.putBranding(branding);
      setBranding(saved);
      onBrandingUpdated?.(saved);
      onToast('White-label branding saved');
    } catch (err) {
      onToast(err instanceof Error ? err.message : 'Failed to save branding');
    } finally {
      setSavingBrand(false);
    }
  };

  return (
    <div className="space-y-6 mt-6">
      {/* Multi-User RBAC */}
      <section className="space-y-2">
        <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
          Team Accounts &amp; Roles
        </h2>
        <div className="rounded-lg k-panel p-4 space-y-4">
          <div className="flex items-start gap-2.5">
            <Users className="w-4 h-4 text-[var(--k-accent)] shrink-0 mt-0.5" />
            <div>
              <h3 className="text-[13px] font-medium text-[var(--k-text)]">Role-Based Access Control (RBAC)</h3>
              <p className="text-xs text-[var(--k-text-muted)] mt-0.5">
                Create scoped <strong>Technician</strong> (can control &amp; patch allowed device groups) or{' '}
                <strong>Viewer</strong> (read-only dashboards &amp; view-only screens) accounts.
              </p>
            </div>
          </div>

          <form onSubmit={handleCreateUser} className="space-y-2.5">
            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
              <input
                value={newUsername}
                onChange={(e) => setNewUsername(e.target.value)}
                placeholder="Username"
                className="px-3 py-1.5 rounded-md k-input text-xs"
                required
              />
              <input
                type="password"
                value={newPassword}
                onChange={(e) => setNewPassword(e.target.value)}
                placeholder="Password (8+ chars)"
                className="px-3 py-1.5 rounded-md k-input text-xs"
                required
                minLength={8}
              />
              <select
                value={newRole}
                onChange={(e) => setNewRole(e.target.value as UserRole)}
                className="px-3 py-1.5 rounded-md k-input text-xs"
              >
                <option value="admin">Admin (Full Access)</option>
                <option value="technician">Technician (Operate)</option>
                <option value="viewer">Viewer (Read-Only)</option>
              </select>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <input
                value={newGroups}
                onChange={(e) => setNewGroups(e.target.value)}
                placeholder="Allowed device groups (optional, comma-separated — blank = all groups)"
                className="flex-1 min-w-[220px] px-3 py-1.5 rounded-md k-input text-xs"
              />
              <button
                type="submit"
                className="inline-flex items-center justify-center gap-1.5 px-3.5 py-1.5 rounded-md k-btn-primary text-xs font-medium shrink-0"
              >
                <Plus className="w-3.5 h-3.5" />
                Add User
              </button>
            </div>
          </form>

          <div className="divide-y divide-[var(--k-border-subtle)] border border-[var(--k-border)] rounded-md overflow-hidden">
            {users.map((u) => (
              <div key={u.username} className="px-3 py-2.5 flex flex-wrap items-center justify-between gap-2 bg-[var(--k-bg)] text-xs">
                <div className="flex items-center gap-2">
                  <span className="font-medium text-[var(--k-text)]">{u.username}</span>
                  {u.username === currentUsername && (
                    <span className="text-[10px] px-1.5 py-0.5 rounded bg-[var(--k-accent-soft)] text-[var(--k-accent)] font-medium">
                      You
                    </span>
                  )}
                  {u.totp_enabled && (
                    <span className="text-[10px] px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-400 font-medium">
                      2FA
                    </span>
                  )}
                  <span className="text-[var(--k-text-subtle)]">
                    {u.allowed_groups.length > 0 ? `Groups: ${u.allowed_groups.join(', ')}` : 'All groups'}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <select
                    value={u.role}
                    onChange={(e) => handleRoleChange(u, e.target.value as UserRole)}
                    className="px-2 py-1 rounded-md k-input text-xs"
                  >
                    <option value="admin">Admin</option>
                    <option value="technician">Technician</option>
                    <option value="viewer">Viewer</option>
                  </select>
                  {u.username !== currentUsername && (
                    <button
                      onClick={() => handleDeleteUser(u.username)}
                      className="p-1.5 rounded-md text-[var(--k-text-subtle)] hover:text-red-400 hover:bg-red-500/10 transition"
                      title="Delete user"
                    >
                      <Trash2 className="w-3.5 h-3.5" />
                    </button>
                  )}
                </div>
              </div>
            ))}
          </div>
        </div>
      </section>

      {/* White-Label Quick Support & Portal Branding */}
      <section className="space-y-2">
        <h2 className="text-[11px] font-medium uppercase tracking-[0.08em] text-[var(--k-text-subtle)]">
          White-Label Branding
        </h2>
        <form
          onSubmit={handleSaveBranding}
          className="rounded-lg k-panel p-4 space-y-4"
        >
          <div className="flex items-center gap-2">
            <Palette className="w-4 h-4 text-[var(--k-accent)]" />
            <h3 className="text-[13px] font-medium text-[var(--k-text)]">
              Login &amp; Quick Support Portal Identity
            </h3>
          </div>
          <div className="grid grid-cols-1 sm:grid-cols-4 gap-3">
            <label className="space-y-1 text-xs">
              <span className="text-[var(--k-text-muted)]">Brand Name</span>
              <input
                value={branding.brand_name}
                onChange={(e) => setBranding((b) => ({ ...b, brand_name: e.target.value }))}
                className="w-full px-3 py-1.5 rounded-md k-input"
                maxLength={60}
                required
              />
            </label>
            <label className="space-y-1 text-xs sm:col-span-2">
              <span className="text-[var(--k-text-muted)]">Portal Tagline</span>
              <input
                value={branding.tagline}
                onChange={(e) => setBranding((b) => ({ ...b, tagline: e.target.value }))}
                className="w-full px-3 py-1.5 rounded-md k-input"
                maxLength={120}
              />
            </label>
            <label className="space-y-1 text-xs">
              <span className="text-[var(--k-text-muted)]">Accent Color</span>
              <div className="flex items-center gap-2">
                <input
                  type="color"
                  value={branding.accent_color}
                  onChange={(e) => setBranding((b) => ({ ...b, accent_color: e.target.value }))}
                  className="h-8 w-10 rounded-md bg-[var(--k-bg)] border border-[var(--k-border)] cursor-pointer shrink-0"
                />
                <input
                  value={branding.accent_color}
                  onChange={(e) => setBranding((b) => ({ ...b, accent_color: e.target.value }))}
                  className="w-full px-2.5 py-1.5 rounded-md k-input font-mono"
                />
              </div>
            </label>
          </div>
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="flex items-center gap-3">
              <img
                src={branding.logo_data_url || '/icon-192.png'}
                alt="Brand logo preview"
                className="w-9 h-9 rounded-md object-contain bg-[var(--k-bg)] border border-[var(--k-border)] p-1"
              />
              <label className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs font-medium k-btn-secondary cursor-pointer">
                <Upload className="w-3.5 h-3.5" />
                Upload Logo (PNG/JPG/WebP)
                <input
                  type="file"
                  accept="image/png,image/jpeg,image/webp"
                  onChange={handleLogoFile}
                  className="hidden"
                />
              </label>
              {branding.logo_data_url && (
                <button
                  type="button"
                  onClick={() => setBranding((b) => ({ ...b, logo_data_url: null }))}
                  className="text-xs text-[var(--k-text-muted)] hover:text-[var(--k-text)]"
                >
                  Reset Logo
                </button>
              )}
            </div>
            <button
              type="submit"
              disabled={savingBrand}
              className="inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-md text-xs font-medium k-btn-primary"
            >
              <Save className="w-3.5 h-3.5" />
              Save Branding
            </button>
          </div>
        </form>
      </section>
    </div>
  );
};
