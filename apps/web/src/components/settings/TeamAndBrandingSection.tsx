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
      <div className="rounded-xl border border-slate-800 bg-slate-900/60 p-5 space-y-4">
        <div className="flex items-center gap-2">
          <Users className="w-4 h-4 text-orange-400" />
          <h3 className="text-sm font-semibold text-slate-100">Team Accounts &amp; Roles (RBAC)</h3>
        </div>
        <p className="text-xs text-slate-400">
          Create scoped <strong>Technician</strong> (can control &amp; patch allowed device groups) or{' '}
          <strong>Viewer</strong> (read-only dashboards &amp; view-only screens) accounts.
        </p>

        <form onSubmit={handleCreateUser} className="space-y-2.5">
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-2">
            <input
              value={newUsername}
              onChange={(e) => setNewUsername(e.target.value)}
              placeholder="Username"
              className="px-3 py-2 rounded-md k-input text-xs"
              required
            />
            <input
              type="password"
              value={newPassword}
              onChange={(e) => setNewPassword(e.target.value)}
              placeholder="Password (8+ chars)"
              className="px-3 py-2 rounded-md k-input text-xs"
              required
              minLength={8}
            />
            <select
              value={newRole}
              onChange={(e) => setNewRole(e.target.value as UserRole)}
              className="px-3 py-2 rounded-md k-input text-xs"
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
              className="flex-1 min-w-[220px] px-3 py-2 rounded-md k-input text-xs"
            />
            <button
              type="submit"
              className="inline-flex items-center justify-center gap-1.5 px-3.5 py-2 rounded-md k-btn-primary text-xs font-medium shrink-0"
            >
              <Plus className="w-3.5 h-3.5" />
              Add User
            </button>
          </div>
        </form>

        <div className="divide-y divide-slate-800/80 border border-slate-800 rounded-lg overflow-hidden">
          {users.map((u) => (
            <div key={u.username} className="px-3 py-2.5 flex flex-wrap items-center justify-between gap-2 bg-slate-950/50 text-xs">
              <div className="flex items-center gap-2">
                <span className="font-medium text-slate-100">{u.username}</span>
                {u.username === currentUsername && (
                  <span className="text-[10px] px-1.5 py-0.5 rounded bg-orange-500/20 text-orange-300">
                    You
                  </span>
                )}
                {u.totp_enabled && (
                  <span className="text-[10px] px-1.5 py-0.5 rounded bg-emerald-500/15 text-emerald-300">
                    2FA
                  </span>
                )}
                <span className="text-slate-500">
                  {u.allowed_groups.length > 0 ? `Groups: ${u.allowed_groups.join(', ')}` : 'All groups'}
                </span>
              </div>
              <div className="flex items-center gap-2">
                <select
                  value={u.role}
                  onChange={(e) => handleRoleChange(u, e.target.value as UserRole)}
                  className="px-2 py-1 rounded bg-slate-900 border border-slate-800 text-xs text-slate-200"
                >
                  <option value="admin">Admin</option>
                  <option value="technician">Technician</option>
                  <option value="viewer">Viewer</option>
                </select>
                {u.username !== currentUsername && (
                  <button
                    onClick={() => handleDeleteUser(u.username)}
                    className="p-1.5 rounded text-slate-400 hover:text-red-400 hover:bg-slate-800"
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

      {/* White-Label Quick Support & Portal Branding */}
      <form
        onSubmit={handleSaveBranding}
        className="rounded-xl border border-slate-800 bg-slate-900/60 p-5 space-y-4"
      >
        <div className="flex items-center gap-2">
          <Palette className="w-4 h-4 text-orange-400" />
          <h3 className="text-sm font-semibold text-slate-100">
            White-Label Branding (Login &amp; Quick Support Portal)
          </h3>
        </div>
        <div className="grid grid-cols-1 sm:grid-cols-4 gap-3">
          <label className="space-y-1 text-xs">
            <span className="text-slate-400">Brand Name</span>
            <input
              value={branding.brand_name}
              onChange={(e) => setBranding((b) => ({ ...b, brand_name: e.target.value }))}
              className="w-full px-3 py-2 rounded-md k-input"
              maxLength={60}
              required
            />
          </label>
          <label className="space-y-1 text-xs sm:col-span-2">
            <span className="text-slate-400">Portal Tagline</span>
            <input
              value={branding.tagline}
              onChange={(e) => setBranding((b) => ({ ...b, tagline: e.target.value }))}
              className="w-full px-3 py-2 rounded-md k-input"
              maxLength={120}
            />
          </label>
          <label className="space-y-1 text-xs">
            <span className="text-slate-400">Accent Color</span>
            <div className="flex items-center gap-2">
              <input
                type="color"
                value={branding.accent_color}
                onChange={(e) => setBranding((b) => ({ ...b, accent_color: e.target.value }))}
                className="h-9 w-11 rounded bg-slate-950 border border-slate-800 cursor-pointer shrink-0"
              />
              <input
                value={branding.accent_color}
                onChange={(e) => setBranding((b) => ({ ...b, accent_color: e.target.value }))}
                className="w-full px-2.5 py-2 rounded-md k-input font-mono"
              />
            </div>
          </label>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-3">
            <img
              src={branding.logo_data_url || '/icon-192.png'}
              alt="Brand logo preview"
              className="w-10 h-10 rounded-lg object-contain bg-slate-950 border border-slate-800 p-1"
            />
            <label className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs bg-slate-800 hover:bg-slate-700 text-slate-200 border border-slate-700 cursor-pointer">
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
                className="text-xs text-slate-400 hover:text-slate-200"
              >
                Reset Logo
              </button>
            )}
          </div>
          <button
            type="submit"
            disabled={savingBrand}
            className="inline-flex items-center gap-1.5 px-3.5 py-2 rounded-lg text-xs font-medium bg-orange-600 hover:bg-orange-500 text-white"
          >
            <Save className="w-3.5 h-3.5" />
            Save Branding
          </button>
        </div>
      </form>
    </div>
  );
};
