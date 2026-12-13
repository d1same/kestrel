import {
  AuditLogEntry,
  AuthSessionView,
  AuthStatus,
  DeviceSummary,
  DownloadArtifact,
  FleetPolicies,
  SupportLinkRecord,
} from './types';

let memoryToken: string | null = null;
let isEphemeralSession = false;

export function setAuthToken(token: string | null, ephemeral: boolean): void {
  memoryToken = token;
  isEphemeralSession = ephemeral;
  if (!token || ephemeral) {
    try {
      localStorage.removeItem('kestrel_token');
    } catch {
      // ignore
    }
  } else {
    try {
      localStorage.setItem('kestrel_token', token);
    } catch {
      // ignore
    }
  }
}

export function getAuthToken(): string | null {
  if (memoryToken) return memoryToken;
  if (isEphemeralSession) return null;
  try {
    return localStorage.getItem('kestrel_token');
  } catch {
    return null;
  }
}

export function setTrusted2faToken(token: string | null): void {
  try {
    if (!token) {
      localStorage.removeItem('kestrel_2fa_trust');
    } else {
      localStorage.setItem('kestrel_2fa_trust', token);
    }
  } catch {
    // ignore
  }
}

export function getTrusted2faToken(): string | null {
  try {
    return localStorage.getItem('kestrel_2fa_trust');
  } catch {
    return null;
  }
}

export class ApiError extends Error {
  constructor(
    message: string,
    public readonly status: number,
    public readonly totpRequired = false
  ) {
    super(message);
  }
}

async function req<T>(path: string, init: RequestInit = {}): Promise<T> {
  const token = getAuthToken();
  const headers: Record<string, string> = {
    'Content-Type': 'application/json',
    ...(init.headers as Record<string, string> | undefined),
  };
  if (token) {
    headers['Authorization'] = `Bearer ${token}`;
  }
  const res = await fetch(path, { ...init, headers });
  if (!res.ok) {
    let msg = `HTTP ${res.status}`;
    let totpRequired = false;
    try {
      const body = await res.json();
      if (body?.error) msg = body.error;
      if (body?.totp_required) totpRequired = true;
    } catch {
      // ignore
    }
    throw new ApiError(msg, res.status, totpRequired);
  }
  return (await res.json()) as T;
}

export const api = {
  authStatus: () => req<AuthStatus>('/api/auth/status'),
  setupAdmin: (username: string, password: string, ephemeral: boolean) =>
    req<{
      token: string;
      username: string;
      ephemeral: boolean;
      device_trust_token?: string | null;
      enroll_token: string;
      public_url?: string | null;
    }>('/api/auth/setup', {
      method: 'POST',
      body: JSON.stringify({ username, password, ephemeral }),
    }),
  login: (
    username: string,
    password: string,
    ephemeral: boolean,
    totp_code?: string,
    trust_2fa = false,
    device_trust_token?: string | null
  ) =>
    req<{
      token: string;
      username: string;
      ephemeral: boolean;
      device_trust_token?: string | null;
      enroll_token: string;
      public_url?: string | null;
    }>('/api/auth/login', {
      method: 'POST',
      body: JSON.stringify({
        username,
        password,
        ephemeral,
        totp_code: totp_code || null,
        trust_2fa,
        device_trust_token: device_trust_token || null,
      }),
    }),
  logout: () => req<{ ok: boolean }>('/api/auth/logout', { method: 'POST' }),
  createWsTicket: () => req<{ ticket: string }>('/api/auth/ws-ticket', { method: 'POST' }),
  changePassword: (current_password: string, new_password: string) =>
    req<{ ok: boolean }>('/api/auth/change-password', {
      method: 'POST',
      body: JSON.stringify({ current_password, new_password }),
    }),
  totpSetup: () => req<{ secret: string; otpauth_uri: string }>('/api/auth/totp/setup', { method: 'POST' }),
  totpEnable: (secret: string, code: string, password: string) =>
    req<{ ok: boolean; totp_enabled: boolean }>('/api/auth/totp/enable', {
      method: 'POST',
      body: JSON.stringify({ secret, code, password }),
    }),
  totpDisable: (password: string) =>
    req<{ ok: boolean; totp_enabled: boolean }>('/api/auth/totp/disable', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  listSessions: () => req<AuthSessionView[]>('/api/auth/sessions'),
  revokeSession: (sessionId: string) =>
    req<{ ok: boolean }>(`/api/auth/sessions/${encodeURIComponent(sessionId)}`, { method: 'DELETE' }),
  revokeAllOtherSessions: () =>
    req<{ ok: boolean; revoked_count: number; revoked_trusted_devices?: number }>(
      '/api/auth/sessions/revoke-all',
      { method: 'POST' }
    ),
  rotateEnrollToken: () =>
    req<{ enroll_token: string }>('/api/settings/rotate-enroll-token', { method: 'POST' }),
  getPolicies: () => req<FleetPolicies>('/api/settings/policies'),
  putPolicies: (policies: FleetPolicies) =>
    req<FleetPolicies>('/api/settings/policies', {
      method: 'PUT',
      body: JSON.stringify(policies),
    }),
  listDevices: () => req<DeviceSummary[]>('/api/devices'),
  updateDeviceMeta: (
    deviceId: string,
    meta: {
      notes: string;
      tags: string[];
      pinned?: boolean;
      auto_curtain?: boolean;
      auto_block_input?: boolean;
      auto_lock_on_disconnect?: boolean;
    }
  ) =>
    req<{
      notes: string;
      tags: string[];
      pinned: boolean;
      auto_curtain: boolean;
      auto_block_input: boolean;
      auto_lock_on_disconnect: boolean;
    }>(`/api/devices/${encodeURIComponent(deviceId)}/meta`, {
      method: 'PUT',
      body: JSON.stringify(meta),
    }),
  deleteDevice: (deviceId: string) =>
    req<{ ok: boolean }>(`/api/devices/${encodeURIComponent(deviceId)}`, { method: 'DELETE' }),
  wakeDevice: (deviceId: string, mac_address: string) =>
    req<{ ok: boolean; local_broadcast_sent: boolean; relays_notified: number }>(
      `/api/devices/${encodeURIComponent(deviceId)}/wol`,
      { method: 'POST', body: JSON.stringify({ mac_address }) }
    ),
  rebootDevice: (deviceId: string) =>
    req<{ ok: boolean; message: string }>(
      `/api/devices/${encodeURIComponent(deviceId)}/reboot`,
      { method: 'POST' }
    ),
  listSupportLinks: () => req<SupportLinkRecord[]>('/api/support-links'),
  createSupportLink: (label: string, allow_permanent: boolean, expires_in_mins: number) =>
    req<SupportLinkRecord>('/api/support-links', {
      method: 'POST',
      body: JSON.stringify({ label, allow_permanent, expires_in_mins }),
    }),
  deleteSupportLink: (token: string) =>
    req<{ ok: boolean }>(`/api/support-links/${encodeURIComponent(token)}`, { method: 'DELETE' }),
  publicSupportInfo: (token: string) =>
    req<{
      token: string;
      label: string;
      allow_permanent: boolean;
      expires_at: string;
      server_ws_url: string;
      windows_exe_ready: boolean;
      downloads: {
        windows_exe: string;
        windows_cmd: string;
        macos_sh: string;
        linux_sh: string;
      };
    }>(`/api/public/support/${encodeURIComponent(token)}`),
  listDownloads: () => req<DownloadArtifact[]>('/api/downloads'),
  createDownloadTicket: () =>
    req<{ ticket: string }>('/api/downloads/ticket', { method: 'POST' }),
  syncBundledDownloads: (force = true) =>
    req<{
      installed: number;
      updated: number;
      up_to_date: number;
      preserved_custom: number;
      bundled_available: number;
    }>('/api/downloads/sync', {
      method: 'POST',
      body: JSON.stringify({ force }),
    }),
  listAuditLogs: () => req<AuditLogEntry[]>('/api/audit-logs'),
};
