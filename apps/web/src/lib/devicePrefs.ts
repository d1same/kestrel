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
