/**
 * Hardware-accelerated WebCodecs H.264 Annex-B decoder for zero-buffer 60 FPS video editing,
 * paired with a low-latency Web Audio stereo PCM scheduler.
 */

export function isWebCodecsH264Supported(): boolean {
  return typeof window !== 'undefined' && 'VideoDecoder' in window && 'EncodedVideoChunk' in window;
}

function hex2(n: number): string {
  return (n & 0xff).toString(16).toUpperCase().padStart(2, '0');
}

/**
 * Parse exact `avc1.PPCCLL` codec string from an Annex-B SPS NAL unit (type 7).
 * Prevents Chromium WebCodecs from rejecting 1080p/1440p/4K H.264 streams due to a
 * hardcoded Level 3.1 (`avc1.42E01F`) ceiling.
 */
function parseH264CodecFromAnnexB(bytes: Uint8Array): string {
  for (let i = 0; i + 7 < bytes.length; i++) {
    let hdr = -1;
    if (bytes[i] === 0 && bytes[i + 1] === 0 && bytes[i + 2] === 0 && bytes[i + 3] === 1) {
      hdr = i + 4;
    } else if (bytes[i] === 0 && bytes[i + 1] === 0 && bytes[i + 2] === 1) {
      hdr = i + 3;
    }
    if (hdr !== -1 && hdr + 3 < bytes.length && (bytes[hdr] & 0x1f) === 7) {
      const profile = bytes[hdr + 1];
      const constraints = bytes[hdr + 2];
      const level = bytes[hdr + 3];
      return `avc1.${hex2(profile)}${hex2(constraints)}${hex2(level)}`;
    }
  }
  return 'avc1.42E033';
}

export class WebCodecsH264Player {
  private decoder: VideoDecoder | null = null;
  private configured = false;
  private configuredCodec = '';
  private timestampUs = 0;
  private lastKeyframeReqAt = 0;

  constructor(
    private readonly onFrame: (frame: VideoFrame) => void,
    private readonly onNeedKeyframe?: () => void
  ) {}

  private requestKeyframeThrottled(): void {
    const now = performance.now();
    if (now - this.lastKeyframeReqAt >= 1200) {
      this.lastKeyframeReqAt = now;
      this.onNeedKeyframe?.();
    }
  }

  decodeAnnexB(bytes: Uint8Array<ArrayBuffer>, isKeyframe: boolean): boolean {
    if (!isWebCodecsH264Supported()) return false;

    if (!this.decoder || this.decoder.state === 'closed') {
      this.configured = false;
      this.configuredCodec = '';
      this.decoder = new VideoDecoder({
        output: (frame) => this.onFrame(frame),
        error: () => {
          this.configured = false;
          this.configuredCodec = '';
          this.requestKeyframeThrottled();
        },
      });
    }

    if (isKeyframe) {
      const codec = parseH264CodecFromAnnexB(bytes);
      if (!this.configured || codec !== this.configuredCodec) {
        try {
          this.decoder.configure({
            codec,
            optimizeForLatency: true,
            hardwareAcceleration: 'prefer-hardware',
          });
          this.configured = true;
          this.configuredCodec = codec;
        } catch {
          try {
            this.decoder.configure({
              codec,
              optimizeForLatency: true,
              hardwareAcceleration: 'no-preference',
            });
            this.configured = true;
            this.configuredCodec = codec;
          } catch {
            this.requestKeyframeThrottled();
            return false;
          }
        }
      }
    } else if (!this.configured) {
      // Wait for an IDR keyframe and actively ask host to emit one right away
      this.requestKeyframeThrottled();
      return false;
    }

    // Never drop individual H.264 P-frames (breaks reference pictures and freezes WebCodecs!).
    // If decoder backlog genuinely builds up (>10 frames), reset and request a fresh IDR keyframe.
    if (!isKeyframe && this.decoder.decodeQueueSize > 10) {
      try {
        this.decoder.reset();
      } catch {
        // ignore reset error on closing decoder
      }
      this.configured = false;
      this.configuredCodec = '';
      this.requestKeyframeThrottled();
      return false;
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
      this.configured = false;
      this.requestKeyframeThrottled();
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
    this.configuredCodec = '';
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

    const sr = Math.max(8000, Math.min(192000, Math.round(sampleRate || 48000)));
    let buffer: AudioBuffer;
    try {
      buffer = this.ctx.createBuffer(chCount, sampleCount, sr);
    } catch {
      return;
    }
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
