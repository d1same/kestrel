/**
 * Live E2EE Remote Session End-to-End Verification Probe (executed by scripts/verify.ps1).
 * Connects to a live kestrel-server + kestrel-agent over WebSocket, performs the full
 * Ed25519 + X25519 + HKDF-SHA256 + AES-256-GCM handshake, verifies StreamStatus + E2EE Ping/Pong
 * real host RTT, sends a compact binary MouseMove frame, and tears down cleanly.
 */
import assert from 'node:assert/strict';
import {
  blake3Hex,
  ClientEphemeralKeyPair,
  fromBase64,
  handshakeTranscript,
  verifyHostSignature,
} from '../src/lib/crypto.ts';
import { ChannelId, FULL_CAPABILITIES } from '../src/lib/types.ts';

const baseUrl = process.env.KESTREL_VERIFY_BASE;
const bearerToken = process.env.KESTREL_VERIFY_TOKEN;
const deviceId = process.env.KESTREL_VERIFY_DEVICE_ID;
const devicePubB64 = process.env.KESTREL_VERIFY_DEVICE_PUB;

if (!baseUrl || !bearerToken || !deviceId || !devicePubB64) {
  console.error('Missing KESTREL_VERIFY_* env vars');
  process.exit(2);
}

const ticketResp = await fetch(`${baseUrl}/api/auth/ws-ticket`, {
  method: 'POST',
  headers: { Authorization: `Bearer ${bearerToken}` },
});
assert.equal(ticketResp.status, 200, 'ws-ticket must return 200');
const { ticket } = (await ticketResp.json()) as { ticket: string };
assert.ok(ticket && ticket.length > 8, 'ws-ticket must be non-empty');

const wsBase = baseUrl.replace(/^http/, 'ws');
const ws = new WebSocket(`${wsBase}/ws/client?ticket=${encodeURIComponent(ticket)}`);
ws.binaryType = 'arraybuffer';

const sessionId = `sess_verify_${Date.now()}`;
const sidBytes = new TextEncoder().encode(sessionId);
const eph = new ClientEphemeralKeyPair();

let cipher: ReturnType<ClientEphemeralKeyPair['deriveSession']> | null = null;
let gotPong = false;
let gotStreamStatus = false;
let gotVideoFrame = false;
let measuredRtt = 0;
let videoBackend = '';
let audioBackend = '';
let pingSentAt = 0;

const done = new Promise<void>((resolve, reject) => {
  const timer = setTimeout(() => {
    reject(
      new Error(
        `Live E2EE session timeout (pong=${gotPong}, status=${gotStreamStatus}, video=${gotVideoFrame})`
      )
    );
  }, 15_000);

  const checkDone = () => {
    if (gotPong && gotStreamStatus) {
      clearTimeout(timer);
      ws.send(JSON.stringify({ type: 'session_close', session_id: sessionId, reason: 'verify_ok' }));
      ws.close();
      resolve();
    }
  };

  ws.onopen = () => {
    ws.send(
      JSON.stringify({
        type: 'session_request',
        session_id: sessionId,
        target_device_id: deviceId,
        controller_name: 'Verify-E2E',
        client_eph_pub_b64: eph.publicB64,
        requested_caps: FULL_CAPABILITIES,
        pairing_code: null,
      })
    );
  };

  ws.onerror = (ev) => {
    clearTimeout(timer);
    reject(new Error(`WebSocket error: ${String(ev)}`));
  };

  ws.onmessage = async (ev) => {
    try {
      if (ev.data instanceof ArrayBuffer) {
        if (!cipher) return;
        const buf = new Uint8Array(ev.data);
        if (buf.length > 13 && buf[0] === 0x4b) {
          const sidLen = buf[1];
          const channel = buf[2 + sidLen];
          const dv = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
          const seq = Number(dv.getBigUint64(3 + sidLen, false));
          const ct = buf.subarray(11 + sidLen);
          const pt = await cipher.decryptBytesAsync(channel, seq, ct);
          if (channel === ChannelId.Video && pt.length > 24) {
            gotVideoFrame = true;
          }
        }
        return;
      }

      const msg = JSON.parse(String(ev.data));
      if (msg.type === 'session_accept') {
        const derivedId = 'ksl_' + blake3Hex(fromBase64(msg.host_identity_pub_b64)).slice(0, 16);
        assert.equal(derivedId, deviceId, 'device_id BLAKE3 binding must match');
        assert.equal(msg.host_identity_pub_b64, devicePubB64, 'host pubkey must match');

        const transcript = handshakeTranscript(
          sessionId,
          eph.publicB64,
          msg.host_eph_pub_b64,
          msg.granted_caps
        );
        assert.equal(
          verifyHostSignature(msg.host_identity_pub_b64, transcript, msg.transcript_sig_b64),
          true,
          'Ed25519 handshake transcript signature must verify'
        );

        cipher = eph.deriveSession(msg.host_eph_pub_b64, sessionId);

        // 1. Send E2EE host ping
        pingSentAt = performance.now();
        const { seq, ciphertext_b64 } = cipher.encryptJson(ChannelId.Telemetry, {
          kind: 'e2ee_ping',
          nonce: 424242,
          client_ts_ms: Math.round(pingSentAt),
        });
        ws.send(
          JSON.stringify({
            type: 'relay_ciphertext',
            session_id: sessionId,
            channel: ChannelId.Telemetry,
            seq,
            ciphertext_b64,
          })
        );

        // 2. Send compact binary MouseMove fast-path packet
        const movePlain = new Uint8Array(9);
        movePlain[0] = 0x01;
        const mdv = new DataView(movePlain.buffer);
        mdv.setFloat32(1, 0.5, false);
        mdv.setFloat32(5, 0.5, false);
        const binEnc = cipher.encryptBytes(ChannelId.Input, movePlain);
        const pkt = new Uint8Array(2 + sidBytes.length + 1 + 8 + binEnc.ciphertext.length);
        pkt[0] = 0x4b;
        pkt[1] = sidBytes.length;
        pkt.set(sidBytes, 2);
        pkt[2 + sidBytes.length] = ChannelId.Input;
        new DataView(pkt.buffer).setBigUint64(3 + sidBytes.length, BigInt(binEnc.seq), false);
        pkt.set(binEnc.ciphertext, 11 + sidBytes.length);
        ws.send(pkt);
      } else if (msg.type === 'session_reject') {
        clearTimeout(timer);
        reject(new Error(`Session rejected: ${msg.reason}`));
      } else if (msg.type === 'relay_ciphertext' && cipher) {
        const payload = await cipher.decryptJsonAsync<{
          kind: string;
          nonce?: number;
          video_backend?: string;
          audio_backend?: string;
        }>(msg.channel, msg.seq, msg.ciphertext_b64);
        if (payload.kind === 'e2ee_pong' && payload.nonce === 424242) {
          gotPong = true;
          measuredRtt = Math.max(1, Math.round(performance.now() - pingSentAt));
          videoBackend = payload.video_backend || videoBackend;
          audioBackend = payload.audio_backend || audioBackend;
          checkDone();
        } else if (payload.kind === 'stream_status') {
          gotStreamStatus = true;
          videoBackend = payload.video_backend || videoBackend;
          audioBackend = payload.audio_backend || audioBackend;
          checkDone();
        }
      }
    } catch (err) {
      clearTimeout(timer);
      reject(err);
    }
  };
});

await done;
console.log(
  `LIVE E2EE SESSION OK: rtt=${measuredRtt}ms video="${videoBackend}" audio="${audioBackend}" videoFrame=${gotVideoFrame}`
);
