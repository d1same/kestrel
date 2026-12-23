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
  private lastConfigureAt = 0;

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
      // Enforce queue-depth backpressure on keyframes too so an untrusted peer cannot flood
      // keyframe-flagged chunks or thrash decoder.configure() on alternating SPS headers.
      if (this.decoder.decodeQueueSize > 12) {
        try {
          this.decoder.reset();
        } catch {
          // ignore
        }
        this.configured = false;
        this.configuredCodec = '';
        this.requestKeyframeThrottled();
        return false;
      }
      const codec = parseH264CodecFromAnnexB(bytes);
      if (!this.configured || codec !== this.configuredCodec) {
        const now = performance.now();
        if (this.configured && now - this.lastConfigureAt < 250) {
          return false;
        }
        this.lastConfigureAt = now;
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

  get queueSize(): number {
    return this.decoder?.decodeQueueSize ?? 0;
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

const IMA_INDEX_TABLE = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];
const IMA_STEP_TABLE = [
  7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73,
  80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494,
  544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499,
  2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493, 10442,
  11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

function decodeImaNibble(nibble: number, state: { pred: number; idx: number }): number {
  const step = IMA_STEP_TABLE[state.idx];
  let diff = step >> 3;
  if (nibble & 4) diff += step;
  if (nibble & 2) diff += step >> 1;
  if (nibble & 1) diff += step >> 2;
  state.pred = Math.max(-32768, Math.min(32767, nibble & 8 ? state.pred - diff : state.pred + diff));
  state.idx = Math.max(0, Math.min(88, state.idx + IMA_INDEX_TABLE[nibble & 0x0f]));
  return state.pred / 32768;
}

export class LowLatencyAudioPlayer {
  private ctx: AudioContext | null = null;
  private nextStartTime = 0;
  private activeSources = new Set<AudioBufferSourceNode>();

  enable(): void {
    if (!this.ctx) {
      this.ctx = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
      this.nextStartTime = this.ctx.currentTime + 0.04;
    }
    if (this.ctx.state === 'suspended') {
      this.ctx.resume().catch(() => {});
    }
  }

  private stopActiveSources(): void {
    for (const s of this.activeSources) {
      try {
        s.stop();
        s.disconnect();
      } catch {
        // ignore already stopped
      }
    }
    this.activeSources.clear();
  }

  playPcm16(pcmBytes: Uint8Array, sampleRate: number, channels: number, format = 0): void {
    if (!this.ctx || this.ctx.state !== 'running') return;
    // Cap per-frame audio payload (<= 256 KiB and <= 2s duration) to prevent main-thread stall / OOM
    if (pcmBytes.byteLength === 0 || pcmBytes.byteLength > 256 * 1024) return;
    const sr = Math.max(8000, Math.min(192000, Math.round(sampleRate || 48000)));
    let buffer: AudioBuffer;

    if (format === 1) {
      // Kestrel 4:1 Stereo IMA-ADPCM: 6-byte header + 1 byte per subsequent stereo frame
      if (pcmBytes.byteLength < 6) return;
      const sampleCount = 1 + (pcmBytes.byteLength - 6);
      if (sampleCount / sr > 2.0) return;
      try {
        buffer = this.ctx.createBuffer(2, sampleCount, sr);
      } catch {
        return;
      }
      const dv = new DataView(pcmBytes.buffer, pcmBytes.byteOffset, pcmBytes.byteLength);
      const stL = { pred: dv.getInt16(0, true), idx: Math.max(0, Math.min(88, pcmBytes[2])) };
      const stR = { pred: dv.getInt16(3, true), idx: Math.max(0, Math.min(88, pcmBytes[5])) };
      const outL = buffer.getChannelData(0);
      const outR = buffer.getChannelData(1);
      outL[0] = stL.pred / 32768;
      outR[0] = stR.pred / 32768;
      for (let i = 6; i < pcmBytes.byteLength; i++) {
        const b = pcmBytes[i];
        const f = i - 5;
        outL[f] = decodeImaNibble(b & 0x0f, stL);
        outR[f] = decodeImaNibble((b >> 4) & 0x0f, stR);
      }
    } else {
      const chCount = Math.max(1, Math.min(2, channels));
      const sampleCount = Math.floor(pcmBytes.byteLength / (2 * chCount));
      if (sampleCount <= 0 || sampleCount / sr > 2.0) return;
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
    }

    const now = this.ctx.currentTime;
    if (this.nextStartTime < now || this.nextStartTime - now > 0.25 || this.activeSources.size >= 16) {
      this.stopActiveSources();
      this.nextStartTime = now + 0.03;
    }

    const src = this.ctx.createBufferSource();
    src.buffer = buffer;
    src.connect(this.ctx.destination);
    this.activeSources.add(src);
    src.onended = () => {
      this.activeSources.delete(src);
      try {
        src.disconnect();
      } catch {
        // ignore
      }
    };
    src.start(this.nextStartTime);
    this.nextStartTime += buffer.duration;
  }

  close(): void {
    this.stopActiveSources();
    if (this.ctx) {
      this.ctx.close().catch(() => {});
      this.ctx = null;
    }
  }
}
