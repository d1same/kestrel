import test from 'node:test';
import assert from 'node:assert/strict';
import { x25519, ed25519 } from '@noble/curves/ed25519';
import { hkdf } from '@noble/hashes/hkdf';
import { sha256 } from '@noble/hashes/sha256';
import { blake3 } from '@noble/hashes/blake3';
import { gcm } from '@noble/ciphers/aes';
import { bytesToHex } from '@noble/hashes/utils';
import {
  BrowserSessionCipher,
  ClientEphemeralKeyPair,
  handshakeTranscript,
  toBase64,
  verifyHostSignature,
} from '../src/lib/crypto.ts';
import { ChannelId, FULL_CAPABILITIES } from '../src/lib/types.ts';

function deriveHostPair(sessionId: string, clientPubBytes: Uint8Array) {
  const hostSecret = x25519.utils.randomPrivateKey();
  const hostPub = x25519.getPublicKey(hostSecret);
  const shared = x25519.getSharedSecret(hostSecret, clientPubBytes);
  const enc = new TextEncoder();
  const salt = enc.encode(`kestrel-session-v1:${sessionId}`);
  const c2hKey = hkdf(sha256, shared, salt, enc.encode('kestrel-c2h-aes256gcm'), 32);
  const h2cKey = hkdf(sha256, shared, salt, enc.encode('kestrel-h2c-aes256gcm'), 32);
  const pairingKey = hkdf(sha256, shared, salt, enc.encode('kestrel-pairing-v3-key'), 32);
  return { hostPubB64: toBase64(hostPub), c2hKey, h2cKey, pairingKey };
}

function hostEncrypt(
  sessionId: string,
  h2cKey: Uint8Array,
  channel: number,
  seq: bigint,
  plaintext: Uint8Array
): Uint8Array<ArrayBuffer> {
  const nonce = new Uint8Array(12);
  nonce[0] = 0x02;
  new DataView(nonce.buffer).setBigUint64(4, seq, false);
  const sidBytes = new TextEncoder().encode(sessionId);
  const aad = new Uint8Array(sidBytes.length + 1);
  aad.set(sidBytes, 0);
  aad[sidBytes.length] = channel;
  const ct = gcm(h2cKey, nonce, aad).encrypt(plaintext);
  const copy = new Uint8Array(new ArrayBuffer(ct.length));
  copy.set(ct);
  return copy;
}

test('Ed25519 transcript signature & X25519 session derivation', () => {
  const hostIdPriv = ed25519.utils.randomPrivateKey();
  const hostIdPubB64 = toBase64(ed25519.getPublicKey(hostIdPriv));
  const clientEph = new ClientEphemeralKeyPair();
  const sessionId = 'sess_web_unit_01';
  const host = deriveHostPair(sessionId, clientEph.publicBytes);

  const transcript = handshakeTranscript(
    sessionId,
    clientEph.publicB64,
    host.hostPubB64,
    FULL_CAPABILITIES
  );
  const sigB64 = toBase64(ed25519.sign(transcript, hostIdPriv));
  assert.equal(verifyHostSignature(hostIdPubB64, transcript, sigB64), true);

  const tampered = handshakeTranscript(
    sessionId,
    clientEph.publicB64,
    host.hostPubB64,
    { ...FULL_CAPABILITIES, shell: false }
  );
  assert.equal(verifyHostSignature(hostIdPubB64, tampered, sigB64), false);

  const clientCipher = clientEph.deriveSession(host.hostPubB64, sessionId);
  assert.ok(clientCipher instanceof BrowserSessionCipher);

  // Verify relay-blind v3 pairing proof matches keyed BLAKE3 on host
  const devId = 'ksl_0123456789abcdef';
  const expectedHostProof = bytesToHex(
    blake3(new TextEncoder().encode(`kestrel-pair-v3|${sessionId}|${devId}|849217`), {
      key: host.pairingKey,
    })
  );
  assert.equal(clientCipher.pairingProofV3(devId, '849217'), expectedHostProof);
  assert.notEqual(clientCipher.pairingProofV3(devId, '000000'), expectedHostProof);
  clientCipher.destroy();
});

test('64-packet sliding replay window accepts out-of-order and rejects replays', async () => {
  const clientEph = new ClientEphemeralKeyPair();
  const sessionId = 'sess_window_02';
  const host = deriveHostPair(sessionId, clientEph.publicBytes);
  const cipher = clientEph.deriveSession(host.hostPubB64, sessionId);

  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const c1 = hostEncrypt(sessionId, host.h2cKey, ChannelId.Video, 1n, enc.encode('frame-1'));
  const c2 = hostEncrypt(sessionId, host.h2cKey, ChannelId.Video, 2n, enc.encode('frame-2'));
  const c3 = hostEncrypt(sessionId, host.h2cKey, ChannelId.Video, 3n, enc.encode('frame-3'));

  // Out-of-order delivery: 3, then 1, then 2
  assert.equal(dec.decode(await cipher.decryptBytesAsync(ChannelId.Video, 3, c3)), 'frame-3');
  assert.equal(dec.decode(await cipher.decryptBytesAsync(ChannelId.Video, 1, c1)), 'frame-1');
  assert.equal(dec.decode(await cipher.decryptBytesAsync(ChannelId.Video, 2, c2)), 'frame-2');

  // Replay of already-accepted seq must reject
  await assert.rejects(() => cipher.decryptBytesAsync(ChannelId.Video, 2, c2), /replay/i);

  // Wrong channel AAD must reject
  const c4 = hostEncrypt(sessionId, host.h2cKey, ChannelId.Control, 4n, enc.encode('ctrl'));
  await assert.rejects(() => cipher.decryptBytesAsync(ChannelId.Video, 4, c4));

  // Binary fast-path encryptBytes increments sequence cleanly
  const b1 = cipher.encryptBytes(ChannelId.Input, new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8, 9]));
  const b2 = cipher.encryptBytes(ChannelId.Input, new Uint8Array([2, 0, 0, 0, 5, 0, 0, 0, 5]));
  assert.equal(b1.seq, 1);
  assert.equal(b2.seq, 2);
  cipher.destroy();
});
