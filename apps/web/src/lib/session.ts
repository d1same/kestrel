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
const sidEncoder = new TextEncoder();

export interface E2eeTelemetryStats {
  rttMs: number;
  relayRttMs: number | null;
  captureMs: number;
  encodeMs: number;
  bitrateKbps: number;
  videoBackend: string;
  audioBackend: string;
  fpsActual: number;
  droppedFrames: number;
}

export interface SessionCallbacks {
  onAccepted: (info: { grantedCaps: Capabilities; monitors: MonitorInfo[] }) => void;
  onPayload: (channel: number, payload: E2eePayload) => void;
  onLatency: (ms: number) => void;
  onTelemetry?: (stats: E2eeTelemetryStats) => void;
  onFrameGap?: (dropped: number) => void;
  onClosed: (reason: string) => void;
  onError: (msg: string) => void;
}

export class E2eeRemoteSession {
  readonly sessionId: string;
  private readonly sessionIdBytes: Uint8Array;
  private ws: WebSocket | null = null;
  private eph: ClientEphemeralKeyPair | null = null;
  private cipher: BrowserSessionCipher | null = null;
  private pingTimer: number | null = null;
  private pingSentAt = 0;
  private e2eePingMap = new Map<number, number>();
  private lastRelayRttMs: number | null = null;
  private lastVideoFrameId = 0;
  private totalDroppedFrames = 0;
  private lastKeyframeGapReqAt = 0;
  private closed = false;
  private terminalNotified = false;
  private waitingForPairingAck = false;
  private pendingAcceptedInfo: { grantedCaps: Capabilities; monitors: MonitorInfo[] } | null = null;

  constructor(
    private readonly device: DeviceSummary,
    private readonly controllerName: string,
    private readonly callbacks: SessionCallbacks,
    private readonly pairingCode?: string,
    private readonly requestedCaps: Capabilities = FULL_CAPABILITIES
  ) {
    this.sessionId = `sess_${crypto.randomUUID().replace(/-/g, '').slice(0, 16)}`;
    this.sessionIdBytes = sidEncoder.encode(this.sessionId);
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
      // Never transmit ANY hash of the 6-digit pairing code outside E2EE!
      // Send `"e2ee-v3"` sentinel so the host verifies our keyed proof inside the X25519 tunnel.
      const pairingSentinel = cleanPairing ? 'e2ee-v3' : null;
      ws.send(
        JSON.stringify({
          type: 'session_request',
          session_id: this.sessionId,
          target_device_id: this.device.device_id,
          controller_name: this.controllerName,
          client_eph_pub_b64: this.eph!.publicB64,
          requested_caps: this.requestedCaps,
          pairing_code: pairingSentinel,
        })
      );
      this.pingTimer = window.setInterval(() => {
        if (ws.readyState === WebSocket.OPEN) {
          this.pingSentAt = performance.now();
          ws.send(JSON.stringify({ type: 'ping', nonce: Date.now() }));
          if (this.cipher && !this.waitingForPairingAck) {
            const nonce = Math.floor(Math.random() * 0x7fffffff);
            const nowMs = Math.round(performance.now());
            this.e2eePingMap.set(nonce, performance.now());
            if (this.e2eePingMap.size > 16) {
              const firstKey = this.e2eePingMap.keys().next().value;
              if (firstKey !== undefined) this.e2eePingMap.delete(firstKey);
            }
            this.sendPayload(ChannelId.Telemetry, {
              kind: 'e2ee_ping',
              nonce,
              client_ts_ms: nowMs,
            });
          }
        }
      }, 2500);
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
                const gap = this.lastVideoFrameId > 0 ? frameId - this.lastVideoFrameId - 1 : 0;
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
                if (gap > 0) {
                  this.totalDroppedFrames += gap;
                  this.callbacks.onFrameGap?.(gap);
                  // If an H.264 delta frame was dropped by relay/network, request an IDR keyframe immediately
                  // instead of feeding broken references to WebCodecs!
                  if (codec === 'h264' && (flags & 1) === 0) {
                    const now = performance.now();
                    if (now - this.lastKeyframeGapReqAt > 900) {
                      this.lastKeyframeGapReqAt = now;
                      this.requestKeyframe();
                    }
                  }
                }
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
                const format = pt[5];
                const pcmSlice = pt.subarray(6);
                this.callbacks.onPayload(channel, {
                  kind: 'audio_pcm',
                  sample_rate: sampleRate,
                  channels,
                  format,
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
            // 2. Client-side TOFU key pinning by BOTH device_id AND origin+name (catches compromised-relay key swaps!)
            if (this.device.access_mode === 'permanent') {
              try {
                const raw = localStorage.getItem('kestrel_pinned_host_keys');
                const pinned: Record<string, string> = raw ? JSON.parse(raw) : {};
                const prevById = pinned[this.device.device_id];
                const nameSlotKey = `slot:${window.location.origin}:${this.device.name.toLowerCase()}`;
                const prevByName = pinned[nameSlotKey];
                if (prevById && prevById !== msg.host_identity_pub_b64) {
                  this.terminalNotified = true;
                  this.callbacks.onError(
                    'SECURITY ALERT: Host Ed25519 key CHANGED since last verified session (possible relay MITM)! Aborting.'
                  );
                  this.close('tofu_key_mismatch');
                  return;
                }
                if (prevByName && prevByName !== msg.host_identity_pub_b64 && !prevById) {
                  // Warn only if a previously trusted hostname suddenly presents a different Ed25519 identity
                  console.warn(
                    `[Kestrel TOFU] Hostname "${this.device.name}" presented a new Ed25519 identity key (${this.device.device_id}).`
                  );
                }
                if (!prevById || !prevByName) {
                  pinned[this.device.device_id] = msg.host_identity_pub_b64;
                  pinned[nameSlotKey] = msg.host_identity_pub_b64;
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

            const cleanPairing = this.pairingCode ? this.pairingCode.replace(/[\s-]+/g, '') : '';
            if (cleanPairing && this.device.access_mode === 'quick_one_time') {
              // Complete zero-exposure v3 pairing verification inside the authenticated E2EE tunnel
              this.waitingForPairingAck = true;
              this.pendingAcceptedInfo = {
                grantedCaps: msg.granted_caps,
                monitors: msg.monitors || [],
              };
              const proofHex = this.cipher.pairingProofV3(this.device.device_id, cleanPairing);
              this.sendPayload(ChannelId.Control, {
                kind: 'pairing_verify',
                proof_hex: proofHex,
              });
            } else {
              this.callbacks.onAccepted({
                grantedCaps: msg.granted_caps,
                monitors: msg.monitors || [],
              });
              // Fire an immediate E2EE host ping so real RTT appears within ~50ms instead of 3s!
              const nonce = Math.floor(Math.random() * 0x7fffffff);
              this.e2eePingMap.set(nonce, performance.now());
              this.sendPayload(ChannelId.Telemetry, {
                kind: 'e2ee_ping',
                nonce,
                client_ts_ms: Math.round(performance.now()),
              });
            }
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
                if (this.cipher !== cipher) return;
                if (payload.kind === 'pairing_verified') {
                  this.waitingForPairingAck = false;
                  if (payload.ok) {
                    const info = this.pendingAcceptedInfo;
                    this.pendingAcceptedInfo = null;
                    if (info) {
                      this.callbacks.onAccepted(info);
                    }
                    const nonce = Math.floor(Math.random() * 0x7fffffff);
                    this.e2eePingMap.set(nonce, performance.now());
                    this.sendPayload(ChannelId.Telemetry, {
                      kind: 'e2ee_ping',
                      nonce,
                      client_ts_ms: Math.round(performance.now()),
                    });
                  } else if (!this.terminalNotified) {
                    this.terminalNotified = true;
                    this.cleanup();
                    this.callbacks.onError(payload.reason || 'Invalid 6-digit Quick Support pairing code');
                  }
                  return;
                }
                if (payload.kind === 'e2ee_pong') {
                  const sent = this.e2eePingMap.get(payload.nonce);
                  if (sent !== undefined) {
                    this.e2eePingMap.delete(payload.nonce);
                    const rtt = Math.max(1, Math.round(performance.now() - sent));
                    this.callbacks.onLatency(rtt);
                    this.callbacks.onTelemetry?.({
                      rttMs: rtt,
                      relayRttMs: this.lastRelayRttMs,
                      captureMs: payload.capture_ms,
                      encodeMs: payload.encode_ms,
                      bitrateKbps: payload.bitrate_kbps,
                      videoBackend: payload.video_backend,
                      audioBackend: payload.audio_backend,
                      fpsActual: payload.fps_actual,
                      droppedFrames: this.totalDroppedFrames,
                    });
                  }
                  return;
                }
                this.callbacks.onPayload(msg.channel, payload);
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
              this.lastRelayRttMs = Math.max(1, Math.round(performance.now() - this.pingSentAt));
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

  /**
   * Compact zero-JSON, zero-Base64 binary E2EE packet for ultra-low-latency mouse & delta input.
   * Format: [0x4B][sid_len][sid_utf8][channel_u8][seq_be_u64][ciphertext_bytes]
   */
  sendBinaryPacket(channel: number, plaintext: Uint8Array): void {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN || !this.cipher) return;
    const { seq, ciphertext } = this.cipher.encryptBytes(channel, plaintext);
    const sidLen = this.sessionIdBytes.length;
    const pkt = new Uint8Array(2 + sidLen + 1 + 8 + ciphertext.length);
    pkt[0] = 0x4b;
    pkt[1] = sidLen;
    pkt.set(this.sessionIdBytes, 2);
    pkt[2 + sidLen] = channel & 0xff;
    new DataView(pkt.buffer).setBigUint64(3 + sidLen, BigInt(seq), false);
    pkt.set(ciphertext, 11 + sidLen);
    this.ws.send(pkt);
  }

  /** Send compact binary MouseMove (9 bytes plaintext vs ~85 bytes Base64 JSON). */
  sendBinaryMouseMove(x: number, y: number): void {
    const buf = new Uint8Array(9);
    buf[0] = 0x01; // MouseMove opcode
    const dv = new DataView(buf.buffer);
    dv.setFloat32(1, x, false);
    dv.setFloat32(5, y, false);
    this.sendBinaryPacket(ChannelId.Input, buf);
  }

  /** Send compact binary MouseDelta (9 bytes plaintext for Pointer Lock relative mouse). */
  sendBinaryMouseDelta(dx: number, dy: number): void {
    const buf = new Uint8Array(9);
    buf[0] = 0x02; // MouseDelta opcode
    const dv = new DataView(buf.buffer);
    dv.setInt32(1, Math.round(dx), false);
    dv.setInt32(5, Math.round(dy), false);
    this.sendBinaryPacket(ChannelId.Input, buf);
  }

  /** Send compact binary MouseWheel (9 bytes plaintext). */
  sendBinaryMouseWheel(dx: number, dy: number): void {
    const buf = new Uint8Array(9);
    buf[0] = 0x03; // MouseWheel opcode
    const dv = new DataView(buf.buffer);
    dv.setInt32(1, Math.round(dx), false);
    dv.setInt32(5, Math.round(dy), false);
    this.sendBinaryPacket(ChannelId.Input, buf);
  }

  sendViewerFeedback(
    lastFrameId: number,
    decodeQueueDepth: number,
    fpsReceived: number,
    rttMs: number
  ): void {
    this.sendPayload(ChannelId.Telemetry, {
      kind: 'viewer_feedback',
      last_frame_id: lastFrameId,
      decode_queue_depth: decodeQueueDepth,
      fps_received: fpsReceived,
      rtt_ms: rttMs,
      dropped_frames: this.totalDroppedFrames,
    });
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
