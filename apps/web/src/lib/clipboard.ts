import { fromBase64, toBase64 } from './crypto';
import { ClipboardFileEntry } from './types';

interface KestrelDesktopWindow extends Window {
  __KESTREL_DESKTOP__?: boolean;
  __KESTREL_NATIVE_CLIPBOARD__?: boolean;
  ipc?: { postMessage: (msg: string) => void };
}

export type NativeClipboardDetail =
  | { kind: 'text'; text: string; req_id?: string }
  | { kind: 'image'; png_b64: string; width: number; height: number; req_id?: string }
  | { kind: 'files'; files: ClipboardFileEntry[]; req_id?: string }
  | { kind: 'file_chunk'; req_id: string; data_b64: string; eof: boolean; error?: string }
  | { kind: 'empty'; req_id?: string };

export type ClipboardContent =
  | { kind: 'text'; text: string }
  | { kind: 'image'; png_b64: string; width: number; height: number }
  | { kind: 'files'; files: ClipboardFileEntry[] }
  | null;

const MAX_BROWSER_IMAGE_BYTES = 5_500_000;
let nativeReqCounter = 1;

function desktopWin(): KestrelDesktopWindow | null {
  if (typeof window === 'undefined') return null;
  return window as unknown as KestrelDesktopWindow;
}

export function hasNativeDesktopClipboard(): boolean {
  const w = desktopWin();
  return Boolean(w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc);
}

export function setNativeClipboardWatch(enabled: boolean): void {
  const w = desktopWin();
  if (w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc) {
    w.ipc.postMessage(enabled ? 'clipboard_watch:on' : 'clipboard_watch:off');
  }
}

/**
 * Reliable clipboard text copy helper that uses native Desktop Console IPC when available,
 * falling back to navigator.clipboard and execCommand for plain HTTP LAN/VPN browsers.
 */
export async function copyText(text: string): Promise<boolean> {
  const w = desktopWin();
  if (w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc) {
    try {
      w.ipc.postMessage(`clipboard_set_text:${text}`);
      return true;
    } catch {
      // fall through
    }
  }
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

/**
 * Write a Base64-encoded PNG image to the local OS clipboard.
 * Uses native OS arboard IPC inside Kestrel Console (zero permission prompts) or ClipboardItem in browsers.
 */
export async function copyImagePngBase64(pngB64: string): Promise<boolean> {
  if (!pngB64) return false;
  const w = desktopWin();
  if (w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc) {
    try {
      w.ipc.postMessage(`clipboard_set_image:${pngB64}`);
      return true;
    } catch {
      // fall through
    }
  }
  if (
    typeof navigator !== 'undefined' &&
    navigator.clipboard &&
    typeof navigator.clipboard.write === 'function' &&
    typeof ClipboardItem !== 'undefined' &&
    window.isSecureContext
  ) {
    try {
      const bytes = fromBase64(pngB64);
      const blob = new Blob([bytes], { type: 'image/png' });
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      return true;
    } catch {
      return false;
    }
  }
  return false;
}

/**
 * Convert any image Blob (PNG/JPEG/WebP) into a PNG Base64 payload + dimensions for E2EE clipboard transfer.
 */
export async function imageBlobToPngBase64(
  blob: Blob
): Promise<{ png_b64: string; width: number; height: number } | null> {
  try {
    if (blob.type === 'image/png' && blob.size > 0 && blob.size <= MAX_BROWSER_IMAGE_BYTES) {
      const buf = new Uint8Array(await blob.arrayBuffer());
      let width = 0;
      let height = 0;
      // Fast PNG IHDR header read (width @ 16..20, height @ 20..24)
      if (buf.length >= 24 && buf[0] === 0x89 && buf[1] === 0x50) {
        const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
        width = dv.getUint32(16, false);
        height = dv.getUint32(20, false);
      }
      return { png_b64: toBase64(buf), width, height };
    }

    const bitmap = await createImageBitmap(blob);
    try {
      const maxEdge = 2560;
      const scale = Math.min(1, maxEdge / Math.max(bitmap.width, bitmap.height, 1));
      const width = Math.max(1, Math.round(bitmap.width * scale));
      const height = Math.max(1, Math.round(bitmap.height * scale));
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext('2d');
      if (!ctx) return null;
      ctx.drawImage(bitmap, 0, 0, width, height);
      const pngBlob = await new Promise<Blob | null>((resolve) =>
        canvas.toBlob(resolve, 'image/png')
      );
      if (!pngBlob || pngBlob.size === 0 || pngBlob.size > MAX_BROWSER_IMAGE_BYTES) return null;
      const buf = new Uint8Array(await pngBlob.arrayBuffer());
      return { png_b64: toBase64(buf), width, height };
    } finally {
      bitmap.close();
    }
  } catch {
    return null;
  }
}

/**
 * Reads local OS clipboard text OR PNG image.
 * In Kestrel Console: uses native Rust IPC (instant, zero prompts, supports HTTP & HTTPS).
 * In web browsers: uses Async Clipboard API (`read()` for images + text, falling back to `readText()`).
 */
export async function readLocalClipboard(
  force = true,
  timeoutMs = 350
): Promise<ClipboardContent> {
  const w = desktopWin();
  if (w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc) {
    const reqId = `cb_${nativeReqCounter++}`;
    return new Promise<ClipboardContent>((resolve) => {
      let settled = false;
      const finish = (val: ClipboardContent) => {
        if (settled) return;
        settled = true;
        window.removeEventListener('kestrel-native-clipboard', onEvent as EventListener);
        window.clearTimeout(timer);
        resolve(val);
      };
      const onEvent = (ev: CustomEvent<NativeClipboardDetail>) => {
        const d = ev.detail;
        if (!d || d.req_id !== reqId) return;
        if (d.kind === 'text' && d.text) {
          finish({ kind: 'text', text: d.text });
        } else if (d.kind === 'image' && d.png_b64) {
          finish({ kind: 'image', png_b64: d.png_b64, width: d.width, height: d.height });
        } else if (d.kind === 'files' && d.files?.length) {
          finish({ kind: 'files', files: d.files });
        } else {
          finish(null);
        }
      };
      const timer = window.setTimeout(() => finish(null), timeoutMs);
      window.addEventListener('kestrel-native-clipboard', onEvent as EventListener);
      try {
        w.ipc!.postMessage(`clipboard_read:${reqId}|${force ? '1' : '0'}`);
      } catch {
        finish(null);
      }
    });
  }

  if (typeof navigator === 'undefined' || !navigator.clipboard || !window.isSecureContext) {
    return null;
  }

  // Try rich Async Clipboard read() first so browser users can copy/paste images too!
  if (typeof navigator.clipboard.read === 'function') {
    try {
      const items = await navigator.clipboard.read();
      for (const item of items) {
        const imgType = item.types.find((t) => t.startsWith('image/'));
        if (imgType) {
          const blob = await item.getType(imgType);
          const converted = await imageBlobToPngBase64(blob);
          if (converted) {
            return { kind: 'image', ...converted };
          }
        }
      }
      for (const item of items) {
        if (item.types.includes('text/plain')) {
          const blob = await item.getType('text/plain');
          const text = await blob.text();
          if (text) return { kind: 'text', text };
        }
      }
    } catch {
      // Fall back to readText() when browser denies read() or lacks rich clipboard permission
    }
  }

  try {
    const text = await navigator.clipboard.readText();
    if (text) return { kind: 'text', text };
  } catch {
    // ignore
  }
  return null;
}

export async function readNativeClipboardFileChunk(
  path: string,
  offset: number,
  len: number,
  timeoutMs = 5000
): Promise<{ data_b64: string; eof: boolean; error?: string }> {
  const w = desktopWin();
  if (!w?.__KESTREL_NATIVE_CLIPBOARD__ || !w?.ipc) {
    return { data_b64: '', eof: true, error: 'Native clipboard unavailable' };
  }
  const reqId = `cbf_${nativeReqCounter++}`;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (val: { data_b64: string; eof: boolean; error?: string }) => {
      if (settled) return;
      settled = true;
      window.removeEventListener('kestrel-native-clipboard', onEvent as EventListener);
      window.clearTimeout(timer);
      resolve(val);
    };
    const onEvent = (ev: CustomEvent<NativeClipboardDetail>) => {
      const d = ev.detail;
      if (!d || d.kind !== 'file_chunk' || d.req_id !== reqId) return;
      finish({ data_b64: d.data_b64, eof: d.eof, error: d.error });
    };
    const timer = window.setTimeout(
      () => finish({ data_b64: '', eof: true, error: 'Timed out reading clipboard file chunk' }),
      timeoutMs
    );
    window.addEventListener('kestrel-native-clipboard', onEvent as EventListener);
    try {
      w.ipc!.postMessage(`clipboard_read_file_chunk:${reqId}|${offset}|${len}|${path}`);
    } catch {
      finish({ data_b64: '', eof: true, error: 'IPC error' });
    }
  });
}

export function stageNativeClipboardChunk(
  batchId: string,
  filename: string,
  isFirst: boolean,
  dataB64: string
): void {
  const w = desktopWin();
  if (w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc) {
    w.ipc.postMessage(
      `clipboard_stage_chunk:${batchId}|${isFirst ? '1' : '0'}|${filename}|${dataB64}`
    );
  }
}

export function commitNativeClipboardFiles(batchId: string, filenames: string[]): void {
  const w = desktopWin();
  if (w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc && filenames.length > 0) {
    w.ipc.postMessage(`clipboard_stage_commit:${batchId}|${filenames.join('\n')}`);
  }
}

export function clipboardSignature(item: ClipboardContent): string {
  if (!item) return '';
  if (item.kind === 'text') {
    return `t:${item.text.length}:${item.text.slice(0, 64)}:${item.text.slice(-32)}`;
  }
  if (item.kind === 'files') {
    return `f:${item.files.map((f) => `${f.name}:${f.size}`).join('|')}`;
  }
  return `i:${item.width}x${item.height}:${item.png_b64.length}:${item.png_b64.slice(0, 48)}:${item.png_b64.slice(-32)}`;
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
