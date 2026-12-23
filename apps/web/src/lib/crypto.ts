import { x25519, ed25519 } from '@noble/curves/ed25519';
import { hkdf } from '@noble/hashes/hkdf';
import { sha256 } from '@noble/hashes/sha256';
import { blake3 } from '@noble/hashes/blake3';
import { gcm } from '@noble/ciphers/aes';
import { bytesToHex } from '@noble/hashes/utils';
import { type Capabilities, capabilitiesBitmask } from './types.ts';

const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function toBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export function fromBase64(b64: string): Uint8Array<ArrayBuffer> {
  const binary = atob(b64);
  const out = new Uint8Array(new ArrayBuffer(binary.length));
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

export function blake3Hex(data: Uint8Array): string {
  return bytesToHex(blake3(data));
}

export function createBlake3Hasher(): {
  update: (chunk: Uint8Array) => void;
  digestHex: () => string;
} {
  const h = blake3.create();
  return {
    update: (chunk: Uint8Array) => {
      h.update(chunk);
    },
    digestHex: () => bytesToHex(h.digest()),
  };
}

export function handshakeTranscript(
  sessionId: string,
  clientEphPubB64: string,
  hostEphPubB64: string,
  grantedCaps: Capabilities
): Uint8Array {
  return encoder.encode(
    `kestrel-e2ee-v1|${sessionId}|${clientEphPubB64}|${hostEphPubB64}|${capabilitiesBitmask(grantedCaps)}`
  );
}

export function verifyHostSignature(
  hostEd25519PubB64: string,
  transcript: Uint8Array,
  sigB64: string
): boolean {
  try {
    const pub = fromBase64(hostEd25519PubB64);
    const sig = fromBase64(sigB64);
    return ed25519.verify(sig, transcript, pub);
  } catch {
    return false;
  }
}

export class ClientEphemeralKeyPair {
  readonly secret: Uint8Array;
  readonly publicBytes: Uint8Array;
  readonly publicB64: string;

  constructor() {
    this.secret = x25519.utils.randomPrivateKey();
    this.publicBytes = x25519.getPublicKey(this.secret);
    this.publicB64 = toBase64(this.publicBytes);
  }

  deriveSession(hostEphPubB64: string, sessionId: string): BrowserSessionCipher {
    const hostPub = fromBase64(hostEphPubB64);
    if (hostPub.length !== 32) {
      this.secret.fill(0);
      throw new Error('Invalid host X25519 public key length');
    }
    const shared = x25519.getSharedSecret(this.secret, hostPub);
    if (shared.every((b) => b === 0)) {
      this.secret.fill(0);
      shared.fill(0);
      throw new Error('Rejected low-order non-contributory X25519 public key');
    }
    const salt = encoder.encode(`kestrel-session-v1:${sessionId}`);
    const c2hKey = hkdf(sha256, shared, salt, encoder.encode('kestrel-c2h-aes256gcm'), 32);
    const h2cKey = hkdf(sha256, shared, salt, encoder.encode('kestrel-h2c-aes256gcm'), 32);
    const pairingKey = hkdf(sha256, shared, salt, encoder.encode('kestrel-pairing-v3-key'), 32);
    // Wipe ephemeral secret from RAM immediately after derivation.
    this.secret.fill(0);
    shared.fill(0);
    return new BrowserSessionCipher(sessionId, c2hKey, h2cKey, pairingKey);
  }
}

/**
 * Byte-for-byte compatible with Rust `kestrel_crypto::SessionCipher`.
 * Nonce: [direction_byte, 0, 0, 0, seq_be_u64 (8 bytes)].
 * AAD:   UTF8(session_id) || [channel_id].
 *
 * Uses a 64-packet sliding replay window (matching Rust) plus native WebCrypto AES-256-GCM
 * (AES-NI / ARMv8 Crypto) on HTTPS/localhost with fallback to `@noble/ciphers` on plain LAN HTTP.
 */
export class BrowserSessionCipher {
  private readonly sessionId: string;
  private readonly sessionIdBytes: Uint8Array;
  private readonly sendKey: Uint8Array;
  private readonly recvKey: Uint8Array;
  private readonly pairingKey: Uint8Array;
  private readonly aadCache = new Map<number, Uint8Array<ArrayBuffer>>();
  private readonly sendNonce = new Uint8Array(new ArrayBuffer(12));
  private readonly sendNonceView: DataView;
  private subtleRecvKey: CryptoKey | null = null;
  private sendSeq = 0n;
  private lastRecvSeq = 0n;
  private recvWindowBits = 0n;
  private decryptChain: Promise<void> = Promise.resolve();
  private destroyed = false;

  constructor(
    sessionId: string,
    c2hKey: Uint8Array,
    h2cKey: Uint8Array,
    pairingKey: Uint8Array = new Uint8Array(32)
  ) {
    this.sessionId = sessionId;
    this.sessionIdBytes = encoder.encode(sessionId);
    this.sendKey = c2hKey; // Client -> Host (dir 0x01)
    this.recvKey = h2cKey; // Host -> Client (dir 0x02)
    this.pairingKey = pairingKey;
    this.sendNonce[0] = 0x01;
    this.sendNonceView = new DataView(this.sendNonce.buffer);

    if (typeof globalThis !== 'undefined' && globalThis.crypto?.subtle) {
      const keyCopy = new Uint8Array(h2cKey.length);
      keyCopy.set(h2cKey);
      globalThis.crypto.subtle
        .importKey('raw', keyCopy, { name: 'AES-GCM' }, false, ['decrypt'])
        .then((ck) => {
          if (!this.destroyed) {
            this.subtleRecvKey = ck;
          }
          keyCopy.fill(0);
        })
        .catch(() => {
          keyCopy.fill(0);
        });
    }
  }

  /** Relay-blind E2EE Quick Support pairing proof bound to the X25519 session secret. */
  pairingProofV3(deviceId: string, code: string): string {
    const msg = encoder.encode(`kestrel-pair-v3|${this.sessionId}|${deviceId}|${code}`);
    return bytesToHex(blake3(msg, { key: this.pairingKey }));
  }

  private checkReplayWindow(seq: bigint): void {
    if (seq <= 0n) {
      throw new Error(`E2EE replay detected: invalid seq=${seq}`);
    }
    if (seq <= this.lastRecvSeq) {
      const delta = this.lastRecvSeq - seq;
      if (delta >= 64n || ((this.recvWindowBits >> delta) & 1n) !== 0n) {
        throw new Error(`E2EE replay detected: seq=${seq} <= last=${this.lastRecvSeq}`);
      }
    }
  }

  private markReplayWindow(seq: bigint): void {
    if (seq > this.lastRecvSeq) {
      const shift = seq - this.lastRecvSeq;
      if (shift >= 64n) {
        this.recvWindowBits = 1n;
      } else {
        this.recvWindowBits = ((this.recvWindowBits << shift) | 1n) & 0xffffffffffffffffn;
      }
      this.lastRecvSeq = seq;
    } else {
      const delta = this.lastRecvSeq - seq;
      if (delta < 64n) {
        this.recvWindowBits |= 1n << delta;
      }
    }
  }

  private buildNonce(dir: number, seq: bigint): Uint8Array<ArrayBuffer> {
    const nonce = new Uint8Array(new ArrayBuffer(12));
    nonce[0] = dir;
    const view = new DataView(nonce.buffer);
    view.setBigUint64(4, seq, false);
    return nonce;
  }

  private buildAad(channel: number): Uint8Array<ArrayBuffer> {
    const ch = channel & 0xff;
    let aad = this.aadCache.get(ch);
    if (!aad) {
      aad = new Uint8Array(new ArrayBuffer(this.sessionIdBytes.length + 1));
      aad.set(this.sessionIdBytes, 0);
      aad[this.sessionIdBytes.length] = ch;
      this.aadCache.set(ch, aad);
    }
    return aad;
  }

  encryptBytes(channel: number, plaintext: Uint8Array): { seq: number; ciphertext: Uint8Array } {
    this.sendSeq += 1n;
    const seq = this.sendSeq;
    this.sendNonceView.setBigUint64(4, seq, false);
    const aad = this.buildAad(channel);
    const ct = gcm(this.sendKey, this.sendNonce, aad).encrypt(plaintext);
    return { seq: Number(seq), ciphertext: ct };
  }

  encryptJson(channel: number, obj: unknown): { seq: number; ciphertext_b64: string } {
    const pt = encoder.encode(JSON.stringify(obj));
    const { seq, ciphertext } = this.encryptBytes(channel, pt);
    return { seq, ciphertext_b64: toBase64(ciphertext) };
  }

  decryptBytes(channel: number, seqNum: number, ciphertext: Uint8Array): Uint8Array<ArrayBuffer> {
    if (this.destroyed) {
      throw new Error('Session cipher destroyed');
    }
    const seq = BigInt(seqNum);
    this.checkReplayWindow(seq);
    const nonce = this.buildNonce(0x02, seq);
    const aad = this.buildAad(channel);
    const pt = gcm(this.recvKey, nonce, aad).decrypt(ciphertext);
    this.markReplayWindow(seq);
    const copy = new Uint8Array(new ArrayBuffer(pt.length));
    copy.set(pt);
    return copy;
  }

  /**
   * Hardware-accelerated async AES-256-GCM decryption serialized on a strict FIFO promise queue.
   * Advances the 64-packet sliding replay window ONLY AFTER AES-GCM tag verification succeeds.
   */
  decryptBytesAsync(
    channel: number,
    seqNum: number,
    ciphertext: Uint8Array<ArrayBuffer>
  ): Promise<Uint8Array<ArrayBuffer>> {
    const run = async (): Promise<Uint8Array<ArrayBuffer>> => {
      if (this.destroyed) {
        throw new Error('Session cipher destroyed');
      }
      const seq = BigInt(seqNum);
      this.checkReplayWindow(seq);
      const subtleKey = this.subtleRecvKey;
      if (subtleKey && typeof globalThis !== 'undefined' && globalThis.crypto?.subtle) {
        const nonce = this.buildNonce(0x02, seq);
        const aad = this.buildAad(channel);
        const plainBuf = await globalThis.crypto.subtle.decrypt(
          { name: 'AES-GCM', iv: nonce, additionalData: aad },
          subtleKey,
          ciphertext
        );
        if (this.destroyed) {
          throw new Error('Session cipher destroyed');
        }
        this.markReplayWindow(seq);
        return new Uint8Array(plainBuf);
      }
      return this.decryptBytes(channel, seqNum, ciphertext);
    };
    const next = this.decryptChain.then(run, run);
    this.decryptChain = next.then(
      () => undefined,
      () => undefined
    );
    return next;
  }

  decryptJson<T>(channel: number, seqNum: number, ciphertextB64: string): T {
    const ct = fromBase64(ciphertextB64);
    const pt = this.decryptBytes(channel, seqNum, ct);
    return JSON.parse(decoder.decode(pt)) as T;
  }

  async decryptJsonAsync<T>(channel: number, seqNum: number, ciphertextB64: string): Promise<T> {
    const ct = fromBase64(ciphertextB64);
    const pt = await this.decryptBytesAsync(channel, seqNum, ct);
    return JSON.parse(decoder.decode(pt)) as T;
  }

  destroy(): void {
    this.destroyed = true;
    this.subtleRecvKey = null;
    this.sendKey.fill(0);
    this.recvKey.fill(0);
    this.pairingKey.fill(0);
  }
}
