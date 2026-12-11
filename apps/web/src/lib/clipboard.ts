/**
 * Reliable clipboard copy helper that works on both HTTPS and plain HTTP LAN/VPN URLs
 * where `navigator.clipboard` is undefined.
 */
export async function copyText(text: string): Promise<boolean> {
  if (typeof navigator !== 'undefined' && navigator.clipboard && window.isSecureContext) {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      // fall through to execCommand fallback
    }
  }
  try {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.setAttribute('readonly', '');
    ta.style.position = 'fixed';
    ta.style.left = '-9999px';
    ta.style.top = '0';
    document.body.appendChild(ta);
    ta.select();
    ta.setSelectionRange(0, text.length);
    const ok = document.execCommand('copy');
    document.body.removeChild(ta);
    return ok;
  } catch {
    return false;
  }
}

export function formatBytes(bytes?: number | null): string {
  if (bytes == null || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  return `${(kb / 1024).toFixed(2)} MB`;
}

export function buildPublicBaseUrl(serverPublicUrl?: string | null): string {
  if (serverPublicUrl && serverPublicUrl.trim()) {
    return serverPublicUrl.trim().replace(/\/+$/, '');
  }
  return window.location.origin;
}

export function buildAgentWsUrl(serverPublicUrl?: string | null): string {
  const base = buildPublicBaseUrl(serverPublicUrl);
  return `${base.replace(/^https:/, 'wss:').replace(/^http:/, 'ws:')}/ws/agent`;
}
