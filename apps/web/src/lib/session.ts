import { api, getAuthToken } from './api';
import {
  blake3Hex,
  BrowserSessionCipher,
  ClientEphemeralKeyPair,
  fromBase64,
  handshakeTranscript,
  verifyHostSignature,
} from './crypto';
import {
  Capabilities,
  ChannelId,
  DeviceSummary,
  E2eePayload,
  FULL_CAPABILITIES,
  MonitorInfo,
} from './types';

const sidDecoder = new TextDecoder();

export interface SessionCallbacks {
  onAccepted: (info: { grantedCaps: Capabilities; monitors: MonitorInfo[] }) => void;
  onPayload: (channel: number, payload: E2eePayload) => void;
  onLatency: (ms: number) => void;
  onClosed: (reason: string) => void;
  onError: (msg: string) => void;
}

export class E2eeRemoteSession {
  readonly sessionId: string;
  private ws: WebSocket | null = null;
  private eph: ClientEphemeralKeyPair | null = null;
  private cipher: BrowserSessionCipher | null = null;
  private pingTimer: number | null = null;
  private pingSentAt = 0;
  private lastVideoFrameId = 0;
  private closed = false;
  private terminalNotified = false;

  constructor(
    private readonly device: DeviceSummary,
    private readonly controllerName: string,
    private readonly callbacks: SessionCallbacks,
    private readonly pairingCode?: string,
    private readonly requestedCaps: Capabilities = FULL_CAPABILITIES
  ) {
    this.sessionId = `sess_${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`;
  }

  connect(): void {
    void this.connectInternal();
  }

  private async connectInternal(): Promise<void> {
    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    let qs = '';
    try {
      // Request a single-use 60s WS ticket so the vault bearer token never appears in proxy URL logs
      const { ticket } = await api.createWsTicket();
      qs = `?ticket=${encodeURIComponent(ticket)}`;
    } catch {
      const token = getAuthToken();
      qs = token ? `?token=${encodeURIComponent(token)}` : '';
    }
    if (this.closed) return;

    const wsUrl = `${proto}//${window.location.host}/ws/client${qs}`;
    const ws = new WebSocket(wsUrl);
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    this.eph = new ClientEphemeralKeyPair();

    ws.onopen = () => {
      if (this.closed) {
        ws.close();
        return;
      }
      const cleanPairing = this.pairingCode ? this.pairingCode.replace(/[\s-]+/g, '') : '';
      const pairingProof = cleanPairing
        ? `v2:${blake3Hex(
            new TextEncoder().encode(
              `kestrel-pairing-v2:${this.sessionId}:${this.device.device_id}:${this.eph!.publicB64}:${cleanPairing}`
            )
          )}`
        : null;
      ws.send(
        JSON.stringify({
          type: 'session_request',
          session_id: this.sessionId,
          target_device_id: this.device.device_id,
          controller_name: this.controllerName,
          client_eph_pub_b64: this.eph!.publicB64,
          requested_caps: this.requestedCaps,
          pairing_code: pairingProof,
        })
      );
      this.pingTimer = window.setInterval(() => {
        if (ws.readyState === WebSocket.OPEN) {
          this.pingSentAt = performance.now();
          ws.send(JSON.stringify({ type: 'ping', nonce: Date.now() }));
        }
      }, 3000);
    };

    ws.onmessage = (ev) => {
      try {
        // Fast-path: Raw Binary E2EE Video/Audio Frame (FIFO WebCrypto AES-256-GCM, zero Base64, zero JSON!)
        if (ev.data instanceof ArrayBuffer) {
          const cipher = this.cipher;
          if (!cipher) return;
          const buf = new Uint8Array(ev.data);
          if (buf.length < 13 || buf[0] !== 0x4b) return;
          const sidLen = buf[1];
          const hdrEnd = 2 + sidLen + 1 + 8;
          if (buf.length <= hdrEnd) return;
          const frameSid = sidDecoder.decode(buf.subarray(2, 2 + sidLen));
          if (frameSid !== this.sessionId) return;
          const channel = buf[2 + sidLen];
          const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
          const seq = Number(view.getBigUint64(3 + sidLen, false));
          const ciphertext = buf.subarray(hdrEnd);
          cipher
            .decryptBytesAsync(channel, seq, ciphertext)
            .then((pt) => {
              if (this.cipher !== cipher) return;
              if (channel === ChannelId.Video && pt.length > 24) {
                const pv = new DataView(pt.buffer, pt.byteOffset, pt.byteLength);
                const frameId = Number(pv.getBigUint64(0, false));
                if (frameId <= this.lastVideoFrameId) return;
                this.lastVideoFrameId = frameId;
                const monitorId = pv.getUint32(8, false);
                const width = pv.getUint32(12, false);
                const height = pv.getUint32(16, false);
                const codecByte = pt[20];
                const flags = pt[21];
                const captureMs = pv.getUint16(22, false);
                const rawSlice = pt.subarray(24);
                const codec =
                  codecByte === 1
                    ? 'png_lossless'
                    : codecByte === 2
                      ? 'webp'
                      : codecByte === 3
                        ? 'h264'
                        : codecByte === 4
                          ? 'av1'
                          : codecByte === 5
                            ? 'tile_delta'
                            : 'jpeg';
                this.callbacks.onPayload(channel, {
                  kind: 'video_frame',
                  frame_id: frameId,
                  monitor_id: monitorId,
                  width,
                  height,
                  codec,
                  is_keyframe: (flags & 1) !== 0,
                  is_lossless_sharpen: (flags & 2) !== 0,
                  raw_bytes: rawSlice,
                  capture_ms: captureMs,
                });
              } else if (channel === ChannelId.Audio && pt.length > 6) {
                const pv = new DataView(pt.buffer, pt.byteOffset, pt.byteLength);
                const sampleRate = pv.getUint32(0, false);
                const channels = pt[4];
                const pcmSlice = pt.subarray(6);
                this.callbacks.onPayload(channel, {
                  kind: 'audio_pcm',
                  sample_rate: sampleRate,
                  channels,
                  pcm_bytes: pcmSlice,
                });
              }
            })
            .catch((e) => {
              if (this.cipher === cipher && !this.terminalNotified) {
                this.terminalNotified = true;
                this.cleanup();
                this.callbacks.onError(e instanceof Error ? e.message : 'E2EE decryption error');
              }
            });
          return;
        }

        const msg = JSON.parse(String(ev.data));
        switch (msg.type) {
          case 'session_accept': {
            if (!this.eph) return;
            // 1. Verify Ed25519 identity key cryptographically derives this exact device_id
            const derivedId =
              'ksl_' + blake3Hex(fromBase64(msg.host_identity_pub_b64)).slice(0, 16);
            if (
              msg.host_identity_pub_b64 !== this.device.public_key_b64 ||
              derivedId !== this.device.device_id
            ) {
              this.terminalNotified = true;
              this.callbacks.onError(
                'SECURITY ALERT: Host Ed25519 identity key does not match device_id! Aborting session.'
              );
              this.close('identity_mismatch');
              return;
            }
            // 2. Client-side TOFU key pinning for permanent devices (prevents compromised-relay MITM)
            if (this.device.access_mode === 'permanent') {
              try {
                const raw = localStorage.getItem('kestrel_pinned_host_keys');
                const pinned: Record<string, string> = raw ? JSON.parse(raw) : {};
                const prev = pinned[this.device.device_id];
                if (prev && prev !== msg.host_identity_pub_b64) {
                  this.terminalNotified = true;
                  this.callbacks.onError(
                    'SECURITY ALERT: Host Ed25519 key CHANGED since last verified session (possible relay MITM)! Aborting.'
                  );
                  this.close('tofu_key_mismatch');
                  return;
                }
                if (!prev) {
                  pinned[this.device.device_id] = msg.host_identity_pub_b64;
                  localStorage.setItem('kestrel_pinned_host_keys', JSON.stringify(pinned));
                }
              } catch {
                // Storage disabled (e.g., strict private mode); device_id BLAKE3 binding still verified above
              }
            }
            const transcript = handshakeTranscript(
              this.sessionId,
              this.eph.publicB64,
              msg.host_eph_pub_b64,
              msg.granted_caps
            );
            const ok = verifyHostSignature(
              msg.host_identity_pub_b64,
              transcript,
              msg.transcript_sig_b64
            );
            if (!ok) {
              this.terminalNotified = true;
              this.callbacks.onError('SECURITY ALERT: Invalid host handshake signature! Aborting session.');
              this.close('invalid_signature');
              return;
            }
            this.cipher = this.eph.deriveSession(msg.host_eph_pub_b64, this.sessionId);
            this.eph = null;
            this.callbacks.onAccepted({
              grantedCaps: msg.granted_caps,
              monitors: msg.monitors || [],
            });
            break;
          }
          case 'session_reject': {
            this.terminalNotified = true;
            this.callbacks.onError(msg.reason || 'Host rejected session');
            this.cleanup();
            break;
          }
          case 'relay_ciphertext': {
            const cipher = this.cipher;
            if (!cipher || msg.session_id !== this.sessionId) return;
            cipher
              .decryptJsonAsync<E2eePayload>(msg.channel, msg.seq, msg.ciphertext_b64)
              .then((payload) => {
                if (this.cipher === cipher) {
                  this.callbacks.onPayload(msg.channel, payload);
                }
              })
              .catch((e) => {
                if (this.cipher === cipher && !this.terminalNotified) {
                  this.terminalNotified = true;
                  this.cleanup();
                  this.callbacks.onError(e instanceof Error ? e.message : 'E2EE decryption error');
                }
              });
            break;
          }
          case 'session_close': {
            this.terminalNotified = true;
            this.callbacks.onClosed(msg.reason || 'Session closed');
            this.cleanup();
            break;
          }
          case 'pong': {
            if (this.pingSentAt > 0) {
              this.callbacks.onLatency(Math.max(1, Math.round(performance.now() - this.pingSentAt)));
            }
            break;
          }
          case 'error': {
            if (!this.terminalNotified) {
              this.terminalNotified = true;
              this.cleanup();
              this.callbacks.onError(msg.message || 'Server error');
            }
            break;
          }
        }
      } catch (e) {
        if (!this.terminalNotified) {
          this.terminalNotified = true;
          this.cleanup();
          this.callbacks.onError(e instanceof Error ? e.message : 'E2EE decryption error');
        }
      }
    };

    ws.onerror = () => {
      if (!this.closed && !this.terminalNotified) {
        this.terminalNotified = true;
        this.cleanup();
        this.callbacks.onError('WebSocket transport error');
      }
    };

    ws.onclose = () => {
      const shouldNotify = !this.closed && !this.terminalNotified;
      this.cleanup();
      if (shouldNotify) {
        this.terminalNotified = true;
        this.callbacks.onClosed('Connection closed unexpectedly');
      }
    };
  }

  get bufferedAmount(): number {
    return this.ws?.bufferedAmount ?? 0;
  }

  sendPayload(channel: number, payload: E2eePayload): void {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN || !this.cipher) return;
    const { seq, ciphertext_b64 } = this.cipher.encryptJson(channel, payload);
    this.ws.send(
      JSON.stringify({
        type: 'relay_ciphertext',
        session_id: this.sessionId,
        channel,
        seq,
        ciphertext_b64,
      })
    );
  }

  requestKeyframe(): void {
    this.sendPayload(ChannelId.Control, { kind: 'request_keyframe' });
  }

  close(reason = 'controller_disconnect'): void {
    this.closed = true;
    this.terminalNotified = true;
    if (this.ws) {
      if (this.ws.readyState === WebSocket.OPEN) {
        this.ws.send(
          JSON.stringify({
            type: 'session_close',
            session_id: this.sessionId,
            reason,
          })
        );
        this.ws.close();
      } else if (this.ws.readyState === WebSocket.CONNECTING) {
        this.ws.close();
      }
    }
    this.cleanup();
  }

  private cleanup(): void {
    if (this.pingTimer !== null) {
      clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
    if (this.ws) {
      const ws = this.ws;
      this.ws = null;
      ws.onopen = null;
      ws.onmessage = null;
      ws.onerror = null;
      ws.onclose = null;
      if (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING) {
        try {
          ws.close();
        } catch {
          // ignore close errors
        }
      }
    }
    if (this.cipher) {
      this.cipher.destroy();
      this.cipher = null;
    }
  }
}
