use kestrel_crypto::SessionCipher;
use kestrel_proto::{Capabilities, ChannelId};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};
use tracing::debug;

use crate::AgentOutbound;

#[cfg(target_os = "macos")]
fn find_macos_loopback_audio_index() -> Option<String> {
    // Never blindly open `:0` on macOS — index 0 is normally the physical microphone,
    // which triggers macOS's orange mic indicator and meeting recorders (e.g. Granola).
    // Only capture system playback when a real loopback device (BlackHole / Soundflower / Loopback) exists.
    let ffmpeg_bin = crate::video_hw::resolve_trusted_ffmpeg()?;
    let out = Command::new(&ffmpeg_bin)
        .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .ok()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut in_audio = false;
    for line in stderr.lines() {
        if line.contains("AVFoundation audio devices:") {
            in_audio = true;
            continue;
        }
        if !in_audio {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("blackhole")
            || lower.contains("soundflower")
            || lower.contains("loopback")
            || lower.contains("vb-cable")
            || lower.contains("background music")
        {
            // Line looks like: `[AVFoundation indev @ ...] [1] BlackHole 2ch`
            if let Some(after_tag) = line.rsplit('[').next() {
                if let Some(idx) = after_tag.split(']').next() {
                    let idx = idx.trim();
                    if !idx.is_empty() && idx.chars().all(|c| c.is_ascii_digit()) {
                        return Some(format!(":{}", idx));
                    }
                }
            }
        }
    }
    None
}

/// Low-latency stereo 48kHz Int16 PCM audio loopback streamer over Raw Binary E2EE Channel `0x06`.
/// Strictly captures system speaker loopback (never physical microphones) via `ffmpeg` when available,
/// and degrades silently if no loopback device or ffmpeg is present.
pub fn spawn_audio_streamer(
    session_id: String,
    cipher: Arc<Mutex<SessionCipher>>,
    out_tx: mpsc::UnboundedSender<AgentOutbound>,
    stop_rx: watch::Receiver<bool>,
    live_caps: Arc<Mutex<Capabilities>>,
    granted_caps: Arc<Mutex<Capabilities>>,
) {
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let Some(macos_loopback) = find_macos_loopback_audio_index() else {
            debug!("macOS speaker loopback skipped (no BlackHole/Loopback virtual device; refusing to open physical mic)");
            return;
        };

        let Some(ffmpeg_bin) = crate::video_hw::resolve_trusted_ffmpeg() else {
            debug!("audio loopback unavailable (trusted ffmpeg not found)");
            return;
        };
        let mut cmd = Command::new(&ffmpeg_bin);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.args(["-hide_banner", "-loglevel", "error"]);

        #[cfg(target_os = "linux")]
        cmd.args(["-f", "pulse", "-i", "default.monitor"]);
        #[cfg(target_os = "windows")]
        cmd.args(["-f", "dshow", "-i", "audio=virtual-audio-capturer"]);
        #[cfg(target_os = "macos")]
        cmd.args(["-f", "avfoundation", "-i", &macos_loopback]);

        cmd.args([
            "-ac",
            "2",
            "-ar",
            "48000",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let Ok(mut child) = cmd.spawn() else {
            debug!("audio loopback unavailable (ffmpeg failed to spawn)");
            return;
        };
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            return;
        };

        // 20ms stereo 48kHz s16le frame = 48000 * 0.02 * 2ch * 2bytes = 3840 bytes
        let mut pcm_buf = vec![0u8; 3840];
        let sid_bytes = session_id.as_bytes();
        if sid_bytes.len() > 255 {
            let _ = child.kill();
            return;
        }

        while !*stop_rx.borrow() {
            if !granted_caps
                .lock()
                .unwrap()
                .intersect(*live_caps.lock().unwrap())
                .audio
            {
                break;
            }
            if stdout.read_exact(&mut pcm_buf).is_err() {
                break;
            }
            if !granted_caps
                .lock()
                .unwrap()
                .intersect(*live_caps.lock().unwrap())
                .audio
            {
                break;
            }
            // Binary audio payload header: [sample_rate_u32_be (4)][channels_u8 (1)][format_u8=0 s16le (1)] + PCM bytes
            let mut pt = Vec::with_capacity(6 + pcm_buf.len());
            pt.extend_from_slice(&48000u32.to_be_bytes());
            pt.push(2u8);
            pt.push(0u8);
            pt.extend_from_slice(&pcm_buf);

            // Hold cipher mutex across encrypt + channel enqueue so sequence numbers never interleave out-of-order
            let sent = {
                let mut guard = cipher.lock().unwrap();
                match guard.encrypt(ChannelId::Audio as u8, &pt) {
                    Ok((seq, ct)) => {
                        let mut pkt = Vec::with_capacity(2 + sid_bytes.len() + 1 + 8 + ct.len());
                        pkt.push(0x4B);
                        pkt.push(sid_bytes.len() as u8);
                        pkt.extend_from_slice(sid_bytes);
                        pkt.push(ChannelId::Audio as u8);
                        pkt.extend_from_slice(&seq.to_be_bytes());
                        pkt.extend_from_slice(&ct);
                        out_tx.send(AgentOutbound::Binary(pkt)).is_ok()
                    }
                    Err(_) => true,
                }
            };
            if !sent {
                break;
            }
        }

        let _ = child.kill();
        let _ = child.wait();
    });
}
