/**
 * Hardware-accelerated WebCodecs H.264 Annex-B decoder for zero-buffer 60 FPS video editing,
 * paired with a low-latency Web Audio stereo PCM scheduler.
 */

export function isWebCodecsH264Supported(): boolean {
  return typeof window !== 'undefined' && 'VideoDecoder' in window && 'EncodedVideoChunk' in window;
}

export class WebCodecsH264Player {
  private decoder: VideoDecoder | null = null;
  private configured = false;
  private timestampUs = 0;

  constructor(private readonly onFrame: (frame: VideoFrame) => void) {}

  decodeAnnexB(bytes: Uint8Array<ArrayBuffer>, isKeyframe: boolean): boolean {
    if (!isWebCodecsH264Supported()) return false;

    if (!this.decoder || this.decoder.state === 'closed') {
      this.configured = false;
      this.decoder = new VideoDecoder({
        output: (frame) => this.onFrame(frame),
        error: () => {
          this.configured = false;
        },
      });
    }

    if (!this.configured) {
      if (!isKeyframe) return false; // Wait for IDR + SPS/PPS
      try {
        this.decoder.configure({
          codec: 'avc1.42E01F',
          optimizeForLatency: true,
          hardwareAcceleration: 'prefer-hardware',
        });
        this.configured = true;
      } catch {
        return false;
      }
    }

    try {
      this.timestampUs += 16_666;
      const chunk = new EncodedVideoChunk({
        type: isKeyframe ? 'key' : 'delta',
        timestamp: this.timestampUs,
        data: bytes,
      });
      this.decoder.decode(chunk);
      return true;
    } catch {
      return false;
    }
  }

  close(): void {
    try {
      this.decoder?.close();
    } catch {
      // ignore
    }
    this.decoder = null;
    this.configured = false;
  }
}

export class LowLatencyAudioPlayer {
  private ctx: AudioContext | null = null;
  private nextStartTime = 0;

  enable(): void {
    if (!this.ctx) {
      this.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
      this.nextStartTime = this.ctx.currentTime + 0.04;
    }
    if (this.ctx.state === 'suspended') {
      this.ctx.resume().catch(() => {});
    }
  }

  playPcm16(pcmBytes: Uint8Array, sampleRate: number, channels: number): void {
    if (!this.ctx || this.ctx.state !== 'running') return;
    const chCount = Math.max(1, Math.min(2, channels));
    const sampleCount = Math.floor(pcmBytes.byteLength / (2 * chCount));
    if (sampleCount <= 0) return;

    const buffer = this.ctx.createBuffer(chCount, sampleCount, sampleRate || 48000);
    const view = new DataView(pcmBytes.buffer, pcmBytes.byteOffset, pcmBytes.byteLength);
    for (let ch = 0; ch < chCount; ch++) {
      const out = buffer.getChannelData(ch);
      for (let i = 0; i < sampleCount; i++) {
        const s16 = view.getInt16((i * chCount + ch) * 2, true);
        out[i] = s16 / 32768;
      }
    }

    const src = this.ctx.createBufferSource();
    src.buffer = buffer;
    src.connect(this.ctx.destination);

    const now = this.ctx.currentTime;
    if (this.nextStartTime < now || this.nextStartTime - now > 0.25) {
      this.nextStartTime = now + 0.03;
    }
    src.start(this.nextStartTime);
    this.nextStartTime += buffer.duration;
  }

  close(): void {
    if (this.ctx) {
      this.ctx.close().catch(() => {});
      this.ctx = null;
    }
  }
}
