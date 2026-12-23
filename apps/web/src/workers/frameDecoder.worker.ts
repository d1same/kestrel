/// <reference lib="webworker" />
/**
 * Off-main-thread video frame decoder worker (`createImageBitmap` + Transferable `ImageBitmap`).
 * Keeps React HUD, keyboard input, and xterm.js silky smooth at 60 FPS even on 4K frames.
 */
interface DecodeRequest {
  id: number;
  bytes: ArrayBuffer;
  mime: string;
}

self.onmessage = async (ev: MessageEvent<DecodeRequest>) => {
  const { id, bytes, mime } = ev.data;
  try {
    const blob = new Blob([bytes], { type: mime });
    const bitmap = await createImageBitmap(blob);
    (self as unknown as DedicatedWorkerGlobalScope).postMessage({ id, bitmap }, [bitmap]);
  } catch {
    (self as unknown as DedicatedWorkerGlobalScope).postMessage({ id, bitmap: null });
  }
};
