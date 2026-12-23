export type SavedQualityKey = 'smooth' | 'video_60' | 'studio_lossless' | 'crisp_4k' | 'balanced' | 'low';
export type SavedPixelMode = 'fit' | 'fill' | 'pan' | 'scroll';

export interface PerDeviceLocalPrefs {
  monitorIdx?: number;
  quality?: SavedQualityKey;
  audioEnabled?: boolean;
  pixelMode?: SavedPixelMode;
  grabSystemKeys?: boolean;
}

export interface GlobalPrivacyDefaults {
  autoCurtain: boolean;
  autoBlockInput: boolean;
  autoLockOnDisconnect: boolean;
}

const PREFS_KEY = 'kestrel_device_prefs_v1';
const GLOBAL_PRIVACY_KEY = 'kestrel_global_privacy_v1';
const MANUAL_LOCAL_DEVICE_KEY = 'kestrel_this_device_id_v1';

interface InjectedLocalHost {
  deviceIds?: string[];
  hostnames?: string[];
}

function normalizeHostLabel(raw: string): string {
  return raw.trim().toLowerCase().replace(/\.local$/, '');
}

export function getInjectedLocalHost(): { deviceIds: string[]; hostnames: string[] } {
  if (typeof window === 'undefined') {
    return { deviceIds: [], hostnames: [] };
  }
  const injected = (window as unknown as { __KESTREL_LOCAL_HOST__?: InjectedLocalHost })
    .__KESTREL_LOCAL_HOST__;
  return {
    deviceIds: Array.isArray(injected?.deviceIds) ? injected.deviceIds : [],
    hostnames: Array.isArray(injected?.hostnames)
      ? injected.hostnames.map(normalizeHostLabel).filter(Boolean)
      : [],
  };
}

export function getManualLocalDeviceId(): string | null {
  try {
    const val = localStorage.getItem(MANUAL_LOCAL_DEVICE_KEY);
    return val && val.trim() ? val.trim() : null;
  } catch {
    return null;
  }
}

export function setManualLocalDeviceId(deviceId: string | null): void {
  try {
    if (deviceId && deviceId.trim()) {
      localStorage.setItem(MANUAL_LOCAL_DEVICE_KEY, deviceId.trim());
    } else {
      localStorage.removeItem(MANUAL_LOCAL_DEVICE_KEY);
    }
  } catch {
    // ignore storage errors
  }
}

let probedLocalHost: { deviceId: string | null; name: string | null } = {
  deviceId: null,
  name: null,
};

/**
 * Probe the loopback-only local Kestrel Host Agent identity beacon (`127.0.0.1:47821`)
 * so even regular web browsers (Chrome/Edge/Safari/Firefox) automatically recognize "This PC"
 * and block accidental remote-desktop self-connections.
 */
export async function probeLocalAgentIdentity(): Promise<{
  deviceId: string | null;
  name: string | null;
}> {
  if (typeof window === 'undefined' || typeof fetch === 'undefined') {
    return probedLocalHost;
  }
  const ctrl = new AbortController();
  const timer = window.setTimeout(() => ctrl.abort(), 1400);
  try {
    const res = await fetch('http://127.0.0.1:47821/kestrel-local-id', {
      method: 'GET',
      mode: 'cors',
      cache: 'no-store',
      signal: ctrl.signal,
    });
    if (res.ok) {
      const data = (await res.json()) as { device_id?: string; name?: string };
      if (data?.device_id && typeof data.device_id === 'string') {
        probedLocalHost.deviceId = data.device_id.trim();
      }
      if (data?.name && typeof data.name === 'string') {
        probedLocalHost.name = normalizeHostLabel(data.name);
      }
    }
  } catch {
    // No local agent running or private-network probe blocked; fall back cleanly to injected/manual ID
  } finally {
    window.clearTimeout(timer);
  }
  return { ...probedLocalHost };
}

export function isLocalComputer(
  device: { device_id: string; name: string },
  manualLocalDeviceId?: string | null
): boolean {
  const manualId =
    manualLocalDeviceId !== undefined ? manualLocalDeviceId : getManualLocalDeviceId();
  if (manualId && device.device_id === manualId) {
    return true;
  }
  if (probedLocalHost.deviceId && device.device_id === probedLocalHost.deviceId) {
    return true;
  }
  const injected = getInjectedLocalHost();
  if (injected.deviceIds.includes(device.device_id)) {
    return true;
  }
  const normName = normalizeHostLabel(device.name);
  if (normName && (injected.hostnames.includes(normName) || probedLocalHost.name === normName)) {
    return true;
  }
  return false;
}

export function loadDevicePrefs(deviceId: string): PerDeviceLocalPrefs {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return {};
    const all = JSON.parse(raw) as Record<string, PerDeviceLocalPrefs>;
    return all[deviceId] ?? {};
  } catch {
    return {};
  }
}

export function saveDevicePrefs(deviceId: string, patch: Partial<PerDeviceLocalPrefs>): void {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    const all: Record<string, PerDeviceLocalPrefs> = raw ? JSON.parse(raw) : {};
    all[deviceId] = { ...(all[deviceId] ?? {}), ...patch };
    localStorage.setItem(PREFS_KEY, JSON.stringify(all));
  } catch {
    // ignore storage errors
  }
}

export function loadGlobalPrivacyDefaults(): GlobalPrivacyDefaults {
  try {
    const raw = localStorage.getItem(GLOBAL_PRIVACY_KEY);
    if (!raw) {
      return { autoCurtain: false, autoBlockInput: false, autoLockOnDisconnect: false };
    }
    const parsed = JSON.parse(raw) as Partial<GlobalPrivacyDefaults>;
    return {
      autoCurtain: Boolean(parsed.autoCurtain),
      autoBlockInput: Boolean(parsed.autoBlockInput),
      autoLockOnDisconnect: Boolean(parsed.autoLockOnDisconnect),
    };
  } catch {
    return { autoCurtain: false, autoBlockInput: false, autoLockOnDisconnect: false };
  }
}

export function saveGlobalPrivacyDefaults(next: GlobalPrivacyDefaults): void {
  try {
    localStorage.setItem(GLOBAL_PRIVACY_KEY, JSON.stringify(next));
  } catch {
    // ignore storage errors
  }
}
