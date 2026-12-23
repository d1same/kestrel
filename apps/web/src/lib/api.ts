import {
  AlertEventRecord,
  AlertRuleRecord,
  ApiTokenRecord,
  ApprovalRequestRecord,
  AuditChainReport,
  AuditLogEntry,
  AuthSessionView,
  AuthStatus,
  BrandingConfig,
  BulkDeviceOutcome,
  DeviceMetricsResponse,
  DevicePatchCacheEntry,
  DeviceSummary,
  DiskHealthReport,
  DownloadArtifact,
  EventLogsReport,
  FleetPolicies,
  FleetSoftwareCacheEntry,
  JobRunRecord,
  OidcConfig,
  PatchInstallResult,
  PatchScanReport,
  SavedScriptRecord,
  ScheduledJobRecord,
  ScriptRunResult,
  ServiceInfo,
  SoftwareActionResult,
  SoftwareInventoryReport,
  SupportLinkRecord,
  UserAccountRecord,
  UserRole,
  WebhookConfig,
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
      role?: 'admin' | 'technician' | 'viewer';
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
      role?: 'admin' | 'technician' | 'viewer';
      ephemeral: boolean;
      device_trust_token?: string | null;
      enroll_token: string | null;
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
      group?: string;
      pinned?: boolean;
      auto_curtain?: boolean;
      auto_block_input?: boolean;
      auto_lock_on_disconnect?: boolean;
      rollout_channel?: 'stable' | 'canary' | 'pinned' | string;
    }
  ) =>
    req<{
      notes: string;
      tags: string[];
      group: string;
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
  updateDeviceAgent: (deviceId: string) =>
    req<{ ok: boolean; message: string }>(
      `/api/devices/${encodeURIComponent(deviceId)}/update`,
      { method: 'POST' }
    ),
  updateAllAgents: (force = false) =>
    req<{ ok: boolean; triggered: number; skipped_up_to_date: number; devices: string[] }>(
      `/api/devices/update-all${force ? '?force=true' : ''}`,
      { method: 'POST' }
    ),
  bulkDeviceAction: (
    device_ids: string[],
    action: 'update' | 'reboot' | 'scan_patches' | 'run_script',
    script_id?: string
  ) =>
    req<{
      ok: boolean;
      action: string;
      succeeded: number;
      total: number;
      results: BulkDeviceOutcome[];
    }>('/api/devices/bulk-action', {
      method: 'POST',
      body: JSON.stringify({ device_ids, action, script_id: script_id || null }),
    }),
  listPatchCaches: () => req<DevicePatchCacheEntry[]>('/api/rmm/patches'),
  scanDevicePatches: (deviceId: string) =>
    req<PatchScanReport>(`/api/devices/${encodeURIComponent(deviceId)}/patches/scan`, {
      method: 'POST',
    }),
  installDevicePatches: (deviceId: string, packages: string[], include_os: boolean) =>
    req<PatchInstallResult>(`/api/devices/${encodeURIComponent(deviceId)}/patches/install`, {
      method: 'POST',
      body: JSON.stringify({ packages, include_os }),
    }),
  listDeviceServices: (deviceId: string) =>
    req<ServiceInfo[]>(`/api/devices/${encodeURIComponent(deviceId)}/services`),
  controlDeviceService: (deviceId: string, name: string, action: 'start' | 'stop' | 'restart') =>
    req<{ ok: boolean; message: string }>(
      `/api/devices/${encodeURIComponent(deviceId)}/services/action`,
      { method: 'POST', body: JSON.stringify({ name, action }) }
    ),
  listScripts: () => req<SavedScriptRecord[]>('/api/rmm/scripts'),
  createScript: (script: {
    name: string;
    description: string;
    shell: string;
    os_target: string;
    body: string;
  }) =>
    req<SavedScriptRecord>('/api/rmm/scripts', {
      method: 'POST',
      body: JSON.stringify(script),
    }),
  updateScript: (
    id: string,
    script: {
      name: string;
      description: string;
      shell: string;
      os_target: string;
      body: string;
    }
  ) =>
    req<SavedScriptRecord>(`/api/rmm/scripts/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(script),
    }),
  deleteScript: (id: string) =>
    req<{ ok: boolean; deleted: boolean }>(`/api/rmm/scripts/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    }),
  runDeviceScript: (
    deviceId: string,
    opts: { script_id?: string; shell?: string; script?: string; timeout_secs?: number }
  ) =>
    req<ScriptRunResult>(`/api/devices/${encodeURIComponent(deviceId)}/run-script`, {
      method: 'POST',
      body: JSON.stringify(opts),
    }),
  getWebhooks: () => req<WebhookConfig>('/api/settings/webhooks'),
  putWebhooks: (cfg: WebhookConfig) =>
    req<WebhookConfig>('/api/settings/webhooks', {
      method: 'PUT',
      body: JSON.stringify(cfg),
    }),
  testWebhook: (url?: string) =>
    req<{ ok: boolean; status?: number; message?: string; error?: string }>(
      '/api/settings/webhooks/test',
      {
        method: 'POST',
        body: JSON.stringify({ enabled: true, url: url || '' }),
      }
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

  // Alert Rules & Events
  listAlertRules: () => req<AlertRuleRecord[]>('/api/rmm/alerts/rules'),
  createAlertRule: (rule: Omit<AlertRuleRecord, 'id' | 'created_at' | 'updated_at'>) =>
    req<AlertRuleRecord>('/api/rmm/alerts/rules', {
      method: 'POST',
      body: JSON.stringify(rule),
    }),
  updateAlertRule: (id: string, rule: Omit<AlertRuleRecord, 'id' | 'created_at' | 'updated_at'>) =>
    req<AlertRuleRecord>(`/api/rmm/alerts/rules/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(rule),
    }),
  deleteAlertRule: (id: string) =>
    req<{ ok: boolean }>(`/api/rmm/alerts/rules/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listAlertEvents: () => req<AlertEventRecord[]>('/api/rmm/alerts/events'),
  ackAlertEvent: (id: string) =>
    req<{ ok: boolean }>(`/api/rmm/alerts/events/${encodeURIComponent(id)}/ack`, {
      method: 'POST',
    }),

  // Scheduled Jobs & Offline Job Queue
  listSchedules: () => req<ScheduledJobRecord[]>('/api/rmm/schedules'),
  createSchedule: (sched: {
    name: string;
    cron_expr: string;
    action: ScheduledJobRecord['action'];
    target_type: 'all' | 'group' | 'device';
    target_value: string;
    payload?: Record<string, unknown>;
    queue_if_offline: boolean;
    enabled: boolean;
  }) =>
    req<ScheduledJobRecord>('/api/rmm/schedules', {
      method: 'POST',
      body: JSON.stringify(sched),
    }),
  updateSchedule: (
    id: string,
    sched: {
      name: string;
      cron_expr: string;
      action: ScheduledJobRecord['action'];
      target_type: 'all' | 'group' | 'device';
      target_value: string;
      payload?: Record<string, unknown>;
      queue_if_offline: boolean;
      enabled: boolean;
    }
  ) =>
    req<ScheduledJobRecord>(`/api/rmm/schedules/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(sched),
    }),
  deleteSchedule: (id: string) =>
    req<{ ok: boolean }>(`/api/rmm/schedules/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  runScheduleNow: (id: string) =>
    req<{ ok: boolean; dispatched: number }>(`/api/rmm/schedules/${encodeURIComponent(id)}/run`, {
      method: 'POST',
    }),
  listJobRuns: () => req<JobRunRecord[]>('/api/rmm/jobs'),
  queueJobRun: (job: {
    device_id: string;
    action: string;
    name?: string;
    payload?: Record<string, unknown>;
    force_queue?: boolean;
  }) =>
    req<JobRunRecord>('/api/rmm/jobs/queue', {
      method: 'POST',
      body: JSON.stringify(job),
    }),
  cancelQueuedJob: (id: string) =>
    req<{ ok: boolean }>(`/api/rmm/jobs/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  // Software Inventory & Fleet Search
  listSoftwareFleet: (q = '') =>
    req<FleetSoftwareCacheEntry[]>(
      `/api/rmm/software${q.trim() ? `?q=${encodeURIComponent(q.trim())}` : ''}`
    ),
  scanDeviceSoftware: (deviceId: string) =>
    req<SoftwareInventoryReport>(`/api/devices/${encodeURIComponent(deviceId)}/software/scan`, {
      method: 'POST',
    }),
  deviceSoftwareAction: (
    deviceId: string,
    action: 'install' | 'uninstall',
    package_id: string
  ) =>
    req<SoftwareActionResult>(`/api/devices/${encodeURIComponent(deviceId)}/software/action`, {
      method: 'POST',
      body: JSON.stringify({ action, package_id }),
    }),

  // Telemetry History, Event Logs, Disk Health & Power Actions
  getDeviceMetrics: (deviceId: string, hours = 24) =>
    req<DeviceMetricsResponse>(
      `/api/devices/${encodeURIComponent(deviceId)}/metrics?hours=${hours}`
    ),
  getDeviceEventLogs: (deviceId: string, level: 'error' | 'warning' | 'all' = 'error', limit = 50) =>
    req<EventLogsReport>(
      `/api/devices/${encodeURIComponent(deviceId)}/event-logs?level=${level}&limit=${limit}`
    ),
  getDeviceDiskHealth: (deviceId: string) =>
    req<DiskHealthReport>(`/api/devices/${encodeURIComponent(deviceId)}/disk-health`),
  devicePowerAction: (deviceId: string, action: 'reboot' | 'sleep' | 'shutdown') =>
    req<{ ok: boolean; message: string }>(
      `/api/devices/${encodeURIComponent(deviceId)}/power`,
      { method: 'POST', body: JSON.stringify({ action }) }
    ),

  // Fleet Asset Export (Authenticated blob download)
  exportFleetAssets: async (format: 'csv' | 'json'): Promise<string> => {
    const token = getAuthToken();
    const headers: Record<string, string> = {};
    if (token) headers['Authorization'] = `Bearer ${token}`;
    const res = await fetch(`/api/rmm/export?format=${format}`, { headers });
    if (!res.ok) throw new ApiError(`Export failed (HTTP ${res.status})`, res.status);
    return await res.text();
  },

  // Multi-User RBAC (Admin-only)
  listUsers: () => req<UserAccountRecord[]>('/api/users'),
  createUser: (u: {
    username: string;
    password: string;
    role: UserRole;
    allowed_groups: string[];
  }) =>
    req<{ ok: boolean; username: string; role: UserRole; allowed_groups: string[] }>('/api/users', {
      method: 'POST',
      body: JSON.stringify(u),
    }),
  updateUser: (
    username: string,
    u: { role: UserRole; allowed_groups: string[]; new_password?: string }
  ) =>
    req<{ ok: boolean }>(`/api/users/${encodeURIComponent(username)}`, {
      method: 'PUT',
      body: JSON.stringify(u),
    }),
  deleteUser: (username: string) =>
    req<{ ok: boolean }>(`/api/users/${encodeURIComponent(username)}`, { method: 'DELETE' }),

  // White-Label Branding
  getPublicBranding: () => req<BrandingConfig>('/api/public/branding'),
  putBranding: (cfg: BrandingConfig) =>
    req<BrandingConfig>('/api/settings/branding', {
      method: 'PUT',
      body: JSON.stringify(cfg),
    }),

  // Tamper-Evident Audit Chain, Scoped API Tokens, Human Approvals (MCP) & Enterprise OIDC
  verifyAuditChain: () => req<AuditChainReport>('/api/audit/verify'),
  listApiTokens: () => req<ApiTokenRecord[]>('/api/tokens'),
  createApiToken: (payload: {
    name: string;
    role: UserRole;
    allowed_groups?: string[];
    scopes?: string[];
    expires_in_days?: number;
  }) =>
    req<{ token: string; record: ApiTokenRecord }>('/api/tokens', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  revokeApiToken: (id: string) =>
    req<{ ok: boolean }>(`/api/tokens/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  listApprovals: () => req<ApprovalRequestRecord[]>('/api/approvals'),
  decideApproval: (id: string, approve: boolean) =>
    req<{ status: string; result?: unknown }>(`/api/approvals/${encodeURIComponent(id)}/decide`, {
      method: 'POST',
      body: JSON.stringify({ approve }),
    }),
  getOidcConfig: () => req<OidcConfig>('/api/settings/oidc'),
  putOidcConfig: (cfg: OidcConfig) =>
    req<OidcConfig>('/api/settings/oidc', {
      method: 'PUT',
      body: JSON.stringify(cfg),
    }),
  listPasskeys: () =>
    req<Array<{ credential_id: string; username: string; label: string; created_at: string }>>(
      '/api/auth/passkeys'
    ),
  registerPasskeyBegin: () =>
    req<{ challenge: string; rp_id: string; username: string }>('/api/auth/passkeys/register/begin', {
      method: 'POST',
    }),
  registerPasskeyFinish: (payload: {
    credential_id: string;
    label: string;
    public_key_b64: string;
  }) =>
    req<{ credential_id: string; username: string; label: string; created_at: string }>(
      '/api/auth/passkeys/register/finish',
      {
        method: 'POST',
        body: JSON.stringify(payload),
      }
    ),
  deletePasskey: (credentialId: string) =>
    req<{ ok: boolean }>(`/api/auth/passkeys/${encodeURIComponent(credentialId)}`, {
      method: 'DELETE',
    }),
};
