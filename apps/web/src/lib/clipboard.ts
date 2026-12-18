import { blake3Hex, fromBase64, toBase64 } from './crypto';
import { ClipboardFileEntry } from './types';

interface KestrelDesktopWindow extends Window {
  __KESTREL_DESKTOP__?: boolean;
  __KESTREL_NATIVE_CLIPBOARD__?: boolean;
  __KESTREL_CLIPBOARD_PROTO__?: number;
  ipc?: { postMessage: (msg: string) => void };
}

export type NativeClipboardDetail =
  | { kind: 'text'; text: string; req_id?: string }
  | { kind: 'image'; png_b64: string; width: number; height: number; req_id?: string }
  | { kind: 'files'; files: ClipboardFileEntry[]; req_id?: string }
  | { kind: 'file_chunk'; req_id: string; data_b64: string; eof: boolean; error?: string }
  | { kind: 'stage_result'; batch_id: string; ok: boolean; count: number }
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

export function hasNativeClipboardProtoV2(): boolean {
  const w = desktopWin();
  return Boolean(
    w?.__KESTREL_NATIVE_CLIPBOARD__ && w?.ipc && (w.__KESTREL_CLIPBOARD_PROTO__ ?? 1) >= 2
  );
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
  const prevActive = document.activeElement as HTMLElement | null;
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
    try {
      prevActive?.focus({ preventScroll: true });
    } catch {
      // ignore
    }
    return ok;
  } catch {
    try {
      prevActive?.focus({ preventScroll: true });
    } catch {
      // ignore
    }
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
      const maxDim = Math.max(bitmap.width, bitmap.height, 1);
      // Try progressively smaller targets if a dense 4K/5K screenshot exceeds 5.5 MiB as PNG
      for (const maxEdge of [2560, 1920, 1280]) {
        const scale = Math.min(1, maxEdge / maxDim);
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
        if (pngBlob && pngBlob.size > 0 && pngBlob.size <= MAX_BROWSER_IMAGE_BYTES) {
          const buf = new Uint8Array(await pngBlob.arrayBuffer());
          return { png_b64: toBase64(buf), width, height };
        }
        if (scale >= 1 && maxEdge < 2560) break;
      }
      return null;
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
  timeoutMs = 2000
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
        if (!d || !('req_id' in d) || d.req_id !== reqId) return;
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

  const withTimeout = <T,>(p: Promise<T>, ms: number): Promise<T | null> =>
    new Promise((resolve) => {
      const t = window.setTimeout(() => resolve(null), ms);
      p.then(
        (v) => {
          window.clearTimeout(t);
          resolve(v);
        },
        () => {
          window.clearTimeout(t);
          resolve(null);
        }
      );
    });

  // Try rich Async Clipboard read() first so browser users can copy/paste images too!
  if (typeof navigator.clipboard.read === 'function') {
    const items = await withTimeout(navigator.clipboard.read(), Math.min(timeoutMs, 1500));
    if (items) {
      try {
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
  }

  const text = await withTimeout(navigator.clipboard.readText(), Math.min(timeoutMs, 1000));
  if (text) return { kind: 'text', text };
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
  if (!w?.__KESTREL_NATIVE_CLIPBOARD__ || !w?.ipc) return;
  if (hasNativeClipboardProtoV2()) {
    w.ipc.postMessage(
      `clipboard_stage_chunk:${JSON.stringify({
        batch_id: batchId,
        filename,
        is_first: isFirst,
        data_b64: dataB64,
      })}`
    );
  } else {
    // Backward compatibility with pre-v2 Kestrel Console binaries (pipe-delimited IPC)
    const legacyName = filename.replace(/[|\r\n]/g, '_');
    w.ipc.postMessage(
      `clipboard_stage_chunk:${batchId}|${isFirst ? '1' : '0'}|${legacyName}|${dataB64}`
    );
  }
}

export function commitNativeClipboardFiles(batchId: string, filenames: string[]): void {
  const w = desktopWin();
  if (!w?.__KESTREL_NATIVE_CLIPBOARD__ || !w?.ipc || filenames.length === 0) return;
  if (hasNativeClipboardProtoV2()) {
    w.ipc.postMessage(
      `clipboard_stage_commit:${JSON.stringify({
        batch_id: batchId,
        filenames,
      })}`
    );
  } else {
    const legacyNames = filenames.map((n) => n.replace(/[|\r\n]/g, '_')).join('\n');
    w.ipc.postMessage(`clipboard_stage_commit:${batchId}|${legacyNames}`);
  }
}

export function abortNativeClipboardBatch(batchId: string): void {
  const w = desktopWin();
  if (hasNativeClipboardProtoV2() && w?.ipc) {
    w.ipc.postMessage(`clipboard_stage_abort:${batchId}`);
  }
}

export function waitForNativeStageResult(
  batchId: string,
  timeoutMs = 30000
): Promise<{ ok: boolean; count: number }> {
  const w = desktopWin();
  if (!w?.__KESTREL_NATIVE_CLIPBOARD__ || !w?.ipc) {
    return Promise.resolve({ ok: false, count: 0 });
  }
  if (!hasNativeClipboardProtoV2()) {
    // Legacy pre-v2 Console binaries do not emit `stage_result` events
    return new Promise((resolve) =>
      window.setTimeout(() => resolve({ ok: true, count: 1 }), 150)
    );
  }
  return new Promise((resolve) => {
    let settled = false;
    const finish = (val: { ok: boolean; count: number }) => {
      if (settled) return;
      settled = true;
      window.removeEventListener('kestrel-native-clipboard', onEvent as EventListener);
      window.clearTimeout(timer);
      resolve(val);
    };
    const onEvent = (ev: CustomEvent<NativeClipboardDetail>) => {
      const d = ev.detail;
      if (!d || d.kind !== 'stage_result' || d.batch_id !== batchId) return;
      finish({ ok: d.ok, count: d.count });
    };
    const timer = window.setTimeout(() => finish({ ok: false, count: 0 }), timeoutMs);
    window.addEventListener('kestrel-native-clipboard', onEvent as EventListener);
  });
}

const sigEncoder = new TextEncoder();

export function clipboardSignature(item: ClipboardContent): string {
  if (!item) return '';
  if (item.kind === 'text') {
    return `t:${blake3Hex(sigEncoder.encode(item.text))}`;
  }
  if (item.kind === 'files') {
    const raw = item.files.map((f) => `${f.path}\0${f.name}\0${f.size}`).join('\n');
    return `f:${blake3Hex(sigEncoder.encode(raw))}`;
  }
  return `i:${item.width}x${item.height}:${blake3Hex(sigEncoder.encode(item.png_b64))}`;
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
