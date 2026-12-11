import { x25519, ed25519 } from '@noble/curves/ed25519';
import { hkdf } from '@noble/hashes/hkdf';
import { sha256 } from '@noble/hashes/sha256';
import { blake3 } from '@noble/hashes/blake3';
import { gcm } from '@noble/ciphers/aes';
import { bytesToHex } from '@noble/hashes/utils';
import { Capabilities, capabilitiesBitmask } from './types';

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
    const shared = x25519.getSharedSecret(this.secret, hostPub);
    const salt = encoder.encode(`kestrel-session-v1:${sessionId}`);
    const c2hKey = hkdf(sha256, shared, salt, encoder.encode('kestrel-c2h-aes256gcm'), 32);
    const h2cKey = hkdf(sha256, shared, salt, encoder.encode('kestrel-h2c-aes256gcm'), 32);
    // Wipe ephemeral secret from RAM immediately after derivation.
    this.secret.fill(0);
    shared.fill(0);
    return new BrowserSessionCipher(sessionId, c2hKey, h2cKey);
  }
}

/**
 * Byte-for-byte compatible with Rust `kestrel_crypto::SessionCipher`.
 * Nonce: [direction_byte, 0, 0, 0, seq_be_u64 (8 bytes)].
 * AAD:   UTF8(session_id) || [channel_id].
 *
 * Uses native hardware-accelerated WebCrypto AES-256-GCM (AES-NI / ARMv8 Crypto)
 * whenever running in a secure context (HTTPS / localhost), with automatic fallback
 * to pure-JS `@noble/ciphers` on plain LAN HTTP.
 */
export class BrowserSessionCipher {
  private readonly sessionIdBytes: Uint8Array;
  private readonly sendKey: Uint8Array;
  private readonly recvKey: Uint8Array;
  private subtleRecvKey: CryptoKey | null = null;
  private sendSeq = 0n;
  private lastRecvSeq = 0n;
  private destroyed = false;

  constructor(sessionId: string, c2hKey: Uint8Array, h2cKey: Uint8Array) {
    this.sessionIdBytes = encoder.encode(sessionId);
    this.sendKey = c2hKey; // Client -> Host (dir 0x01)
    this.recvKey = h2cKey; // Host -> Client (dir 0x02)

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

  private buildNonce(dir: number, seq: bigint): Uint8Array<ArrayBuffer> {
    const nonce = new Uint8Array(new ArrayBuffer(12));
    nonce[0] = dir;
    const view = new DataView(nonce.buffer);
    view.setBigUint64(4, seq, false);
    return nonce;
  }

  private buildAad(channel: number): Uint8Array<ArrayBuffer> {
    const aad = new Uint8Array(new ArrayBuffer(this.sessionIdBytes.length + 1));
    aad.set(this.sessionIdBytes, 0);
    aad[this.sessionIdBytes.length] = channel & 0xff;
    return aad;
  }

  encryptJson(channel: number, obj: unknown): { seq: number; ciphertext_b64: string } {
    this.sendSeq += 1n;
    const seq = this.sendSeq;
    const nonce = this.buildNonce(0x01, seq);
    const aad = this.buildAad(channel);
    const pt = encoder.encode(JSON.stringify(obj));
    const ct = gcm(this.sendKey, nonce, aad).encrypt(pt);
    return { seq: Number(seq), ciphertext_b64: toBase64(ct) };
  }

  private reserveRecvSeq(seqNum: number): bigint {
    const seq = BigInt(seqNum);
    if (seq <= 0n || seq <= this.lastRecvSeq) {
      throw new Error(`E2EE replay detected: seq=${seqNum} <= last=${this.lastRecvSeq}`);
    }
    this.lastRecvSeq = seq;
    return seq;
  }

  decryptBytes(channel: number, seqNum: number, ciphertext: Uint8Array): Uint8Array<ArrayBuffer> {
    const seq = BigInt(seqNum);
    if (seq <= 0n || seq <= this.lastRecvSeq) {
      throw new Error(`E2EE replay detected: seq=${seqNum} <= last=${this.lastRecvSeq}`);
    }
    const nonce = this.buildNonce(0x02, seq);
    const aad = this.buildAad(channel);
    const pt = gcm(this.recvKey, nonce, aad).decrypt(ciphertext);
    this.lastRecvSeq = seq;
    const copy = new Uint8Array(new ArrayBuffer(pt.length));
    copy.set(pt);
    return copy;
  }

  /**
   * Hardware-accelerated async AES-256-GCM decryption for high-bandwidth binary video/audio frames.
   * Validates & advances monotonic sequence number synchronously before awaiting WebCrypto so
   * replay protection stays strictly ordered even with concurrent frames.
   */
  async decryptBytesAsync(
    channel: number,
    seqNum: number,
    ciphertext: Uint8Array<ArrayBuffer>
  ): Promise<Uint8Array<ArrayBuffer>> {
    const subtleKey = this.subtleRecvKey;
    if (subtleKey && typeof globalThis !== 'undefined' && globalThis.crypto?.subtle) {
      const seq = this.reserveRecvSeq(seqNum);
      const nonce = this.buildNonce(0x02, seq);
      const aad = this.buildAad(channel);
      const plainBuf = await globalThis.crypto.subtle.decrypt(
        { name: 'AES-GCM', iv: nonce, additionalData: aad },
        subtleKey,
        ciphertext
      );
      return new Uint8Array(plainBuf);
    }
    return this.decryptBytes(channel, seqNum, ciphertext);
  }

  decryptJson<T>(channel: number, seqNum: number, ciphertextB64: string): T {
    const ct = fromBase64(ciphertextB64);
    const pt = this.decryptBytes(channel, seqNum, ct);
    return JSON.parse(decoder.decode(pt)) as T;
  }

  destroy(): void {
    this.destroyed = true;
    this.subtleRecvKey = null;
    this.sendKey.fill(0);
    this.recvKey.fill(0);
  }
}
