import { AuditLogEntry, AuthStatus, DeviceSummary, SupportLinkRecord } from './types';

// In ephemeral (Public-PC) mode, token lives ONLY in JS RAM — zero localStorage/cookie footprint.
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
    try {
      const body = await res.json();
      if (body?.error) msg = body.error;
    } catch {
      // ignore
    }
    throw new Error(msg);
  }
  return (await res.json()) as T;
}

export const api = {
  authStatus: () => req<AuthStatus>('/api/auth/status'),
  setupAdmin: (username: string, password: string, ephemeral: boolean) =>
    req<{ token: string; username: string; ephemeral: boolean; enroll_token: string }>('/api/auth/setup', {
      method: 'POST',
      body: JSON.stringify({ username, password, ephemeral }),
    }),
  login: (username: string, password: string, ephemeral: boolean) =>
    req<{ token: string; username: string; ephemeral: boolean; enroll_token: string }>('/api/auth/login', {
      method: 'POST',
      body: JSON.stringify({ username, password, ephemeral }),
    }),
  logout: () => req<{ ok: boolean }>('/api/auth/logout', { method: 'POST' }),
  createQrChallenge: () =>
    req<{ challenge_id: string; poll_secret: string; expires_at: string; qr_payload: string }>(
      '/api/auth/qr/create',
      { method: 'POST' }
    ),
  approveQrChallenge: (challenge_id: string) =>
    req<{ ok: boolean }>('/api/auth/qr/approve', {
      method: 'POST',
      body: JSON.stringify({ challenge_id }),
    }),
  pollQrChallenge: (challenge_id: string, secret: string) =>
    req<{ status: string; token?: string; username?: string; ephemeral?: boolean }>(
      `/api/auth/qr/poll/${encodeURIComponent(challenge_id)}?secret=${encodeURIComponent(secret)}`
    ),
  listDevices: () => req<DeviceSummary[]>('/api/devices'),
  deleteDevice: (deviceId: string) =>
    req<{ ok: boolean }>(`/api/devices/${encodeURIComponent(deviceId)}`, { method: 'DELETE' }),
  wakeDevice: (deviceId: string, mac_address: string) =>
    req<{ ok: boolean; local_broadcast_sent: boolean; relays_notified: number }>(
      `/api/devices/${encodeURIComponent(deviceId)}/wol`,
      { method: 'POST', body: JSON.stringify({ mac_address }) }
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
      downloads: {
        windows_exe: string;
        windows_cmd: string;
        macos_sh: string;
        linux_sh: string;
      };
    }>(`/api/public/support/${encodeURIComponent(token)}`),
  listAuditLogs: () => req<AuditLogEntry[]>('/api/audit-logs'),
};
