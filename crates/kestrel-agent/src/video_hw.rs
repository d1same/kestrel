use anyhow::{Context, Result};
use std::collections::VecDeque;
use std::io::{Read, Write};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static VERIFIED_ENCODERS: OnceLock<Vec<HwEncoderKind>> = OnceLock::new();

/// Resolve `ffmpeg` strictly from trusted system/admin directories or alongside our own signed
/// `kestrel-agent` executable so a bundled/installer `ffmpeg` always works while untrusted user
/// Downloads/`%TEMP%` binaries are still blocked.
pub(crate) fn resolve_trusted_ffmpeg() -> Option<std::path::PathBuf> {
    // 0. Always check sibling `ffmpeg(.exe)` next to our own running executable first (bundled installs)
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(windows)]
            let sibling = dir.join("ffmpeg.exe");
            #[cfg(not(windows))]
            let sibling = dir.join("ffmpeg");
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    #[cfg(windows)]
    {
        let mut trusted_roots: Vec<std::path::PathBuf> = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "SystemRoot"] {
            if let Ok(val) = std::env::var(env_key) {
                if !val.trim().is_empty() {
                    trusted_roots.push(std::path::PathBuf::from(val));
                }
            }
        }
        // Check well-known admin-owned install locations first
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(pf) = std::env::var("ProgramFiles") {
            candidates.push(std::path::PathBuf::from(&pf).join("Kestrel Host Agent").join("ffmpeg.exe"));
            candidates.push(std::path::PathBuf::from(&pf).join("ffmpeg").join("bin").join("ffmpeg.exe"));
        }
        if let Ok(sys_root) = std::env::var("SystemRoot") {
            candidates.push(std::path::PathBuf::from(sys_root).join("System32").join("ffmpeg.exe"));
        }
        // Only accept PATH entries located strictly under ProgramFiles / ProgramFiles(x86) / SystemRoot
        if let Ok(path_env) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_env) {
                let norm = dir.to_string_lossy().to_ascii_lowercase();
                let is_trusted_root = trusted_roots.iter().any(|r| {
                    let rl = r.to_string_lossy().to_ascii_lowercase();
                    !rl.is_empty() && (norm == rl || norm.starts_with(&format!("{}\\", rl)))
                });
                if is_trusted_root {
                    candidates.push(dir.join("ffmpeg.exe"));
                }
            }
        }
        for cand in candidates {
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        for p in [
            "/usr/bin/ffmpeg",
            "/usr/local/bin/ffmpeg",
            "/opt/homebrew/bin/ffmpeg",
        ] {
            let pb = std::path::PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
        None
    }
}

fn hidden_ffmpeg_command() -> Option<Command> {
    let bin = resolve_trusted_ffmpeg()?;
    #[cfg(windows)]
    {
        let mut cmd = Command::new(bin);
        cmd.creation_flags(CREATE_NO_WINDOW);
        Some(cmd)
    }
    #[cfg(not(windows))]
    {
        Some(Command::new(bin))
    }
}

/// Hardware-accelerated H.264 encoder backend detected on the host machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HwEncoderKind {
    Nvenc,
    VideoToolbox,
    Qsv,
    Amf,
    Mf,
    Vaapi,
    Libx264,
}

impl HwEncoderKind {
    pub fn ffmpeg_codec(self) -> &'static str {
        match self {
            Self::Nvenc => "h264_nvenc",
            Self::VideoToolbox => "h264_videotoolbox",
            Self::Qsv => "h264_qsv",
            Self::Amf => "h264_amf",
            Self::Mf => "h264_mf",
            Self::Vaapi => "h264_vaapi",
            Self::Libx264 => "libx264",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Nvenc => "H264 NVENC",
            Self::VideoToolbox => "H264 VideoToolbox",
            Self::Qsv => "H264 QuickSync",
            Self::Amf => "H264 AMF",
            Self::Mf => "H264 MediaFoundation",
            Self::Vaapi => "H264 VAAPI",
            Self::Libx264 => "H264 Zero-Latency",
        }
    }
}

/// Probe a candidate encoder with a tiny 128x128 1-frame encode so we never waste seconds trying
/// unavailable GPU encoders (e.g. NVENC/QSV on an AMD Radeon host) during live sessions.
fn probe_encoder_works(kind: HwEncoderKind) -> bool {
    let Some(mut cmd) = hidden_ffmpeg_command() else {
        return false;
    };
    cmd.args(["-hide_banner", "-loglevel", "quiet"]);
    if kind == HwEncoderKind::Vaapi {
        cmd.args(["-vaapi_device", "/dev/dri/renderD128"]);
    }
    cmd.args([
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=128x128:r=30:d=0.05",
        "-frames:v",
        "1",
    ]);
    if kind == HwEncoderKind::Vaapi {
        cmd.args(["-vf", "format=nv12,hwupload"]);
    } else {
        cmd.args(["-pix_fmt", "yuv420p"]);
    }
    let Ok(status) = cmd
        .args(["-c:v", kind.ffmpeg_codec(), "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    else {
        return false;
    };
    status.success()
}

/// Return cached, hardware-verified ordered list of working H.264 encoders (fastest HW first,
/// libx264 fallback last).
pub fn detect_hw_encoders() -> Vec<HwEncoderKind> {
    VERIFIED_ENCODERS
        .get_or_init(|| {
            let Some(mut cmd) = hidden_ffmpeg_command() else {
                return Vec::new();
            };
            let Ok(out) = cmd
                .args(["-hide_banner", "-encoders"])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
            else {
                return Vec::new();
            };
            if !out.status.success() {
                return Vec::new();
            }
            let text = String::from_utf8_lossy(&out.stdout);
            let mut listed = Vec::new();
            #[cfg(target_os = "macos")]
            {
                if text.contains("h264_videotoolbox") {
                    listed.push(HwEncoderKind::VideoToolbox);
                }
            }
            #[cfg(target_os = "windows")]
            {
                if text.contains("h264_nvenc") {
                    listed.push(HwEncoderKind::Nvenc);
                }
                if text.contains("h264_qsv") {
                    listed.push(HwEncoderKind::Qsv);
                }
                if text.contains("h264_amf") {
                    listed.push(HwEncoderKind::Amf);
                }
                if text.contains("h264_mf") {
                    listed.push(HwEncoderKind::Mf);
                }
            }
            #[cfg(target_os = "linux")]
            {
                if text.contains("h264_nvenc") {
                    listed.push(HwEncoderKind::Nvenc);
                }
                if text.contains("h264_vaapi") {
                    listed.push(HwEncoderKind::Vaapi);
                }
            }
            if text.contains("libx264") {
                listed.push(HwEncoderKind::Libx264);
            }

            // Keep only encoders that actually initialize on this machine's GPU/CPU
            let mut verified = Vec::new();
            for kind in listed {
                if kind == HwEncoderKind::Libx264 || probe_encoder_works(kind) {
                    verified.push(kind);
                }
            }
            verified
        })
        .clone()
}

/// Detect the fastest available H.264 encoder via `ffmpeg -encoders`.
pub fn detect_hw_encoder() -> Option<HwEncoderKind> {
    detect_hw_encoders().into_iter().next()
}

/// Human-readable status of H.264 hardware encoding capability for UI diagnostics.
pub fn video_hw_status() -> (String, bool) {
    if let Some(kind) = detect_hw_encoder() {
        (kind.label().into(), true)
    } else if resolve_trusted_ffmpeg().is_none() {
        ("Dirty-Tile Delta (ffmpeg not bundled)".into(), false)
    } else {
        ("Dirty-Tile Delta (no H.264 encoder)".into(), false)
    }
}

pub struct EncodedH264Unit {
    pub bytes: Vec<u8>,
    pub is_keyframe: bool,
}

/// Bounded non-blocking ring queue between ffmpeg stdout reader and `push_rgb_frame()`.
/// Dropping the oldest unit instead of blocking `stdout.read` eliminates bidirectional pipe deadlocks!
struct H264UnitQueue {
    buf: Mutex<(VecDeque<EncodedH264Unit>, bool)>,
    cv: Condvar,
}

impl H264UnitQueue {
    fn new() -> Self {
        Self {
            buf: Mutex::new((VecDeque::with_capacity(8), false)),
            cv: Condvar::new(),
        }
    }

    fn push(&self, unit: EncodedH264Unit) {
        let mut g = self.buf.lock().unwrap();
        if g.0.len() >= 8 {
            g.0.pop_front();
        }
        g.0.push_back(unit);
        self.cv.notify_one();
    }

    fn close(&self) {
        let mut g = self.buf.lock().unwrap();
        g.1 = true;
        self.cv.notify_all();
    }

    fn drain_now(&self, out: &mut Vec<EncodedH264Unit>) {
        let mut g = self.buf.lock().unwrap();
        out.extend(g.0.drain(..));
    }

    fn drain_wait(&self, timeout: std::time::Duration, out: &mut Vec<EncodedH264Unit>) {
        let mut g = self.buf.lock().unwrap();
        if g.0.is_empty() && !g.1 {
            let (ng, _) = self.cv.wait_timeout(g, timeout).unwrap();
            g = ng;
        }
        out.extend(g.0.drain(..));
    }
}

/// Zero-latency Annex-B H.264 hardware/software streaming encoder backed by an `ffmpeg` subprocess.
/// Pipes raw RGB24 frames in and extracts individual Annex-B Access Units for browser WebCodecs `VideoDecoder`.
pub struct H264StreamEncoder {
    pub width: u32,
    pub height: u32,
    pub bitrate_kbps: u32,
    pub kind: HwEncoderKind,
    child: Child,
    stdin: ChildStdin,
    queue: Arc<H264UnitQueue>,
}

impl H264StreamEncoder {
    pub fn spawn(width: u32, height: u32, fps: u8, bitrate_kbps: u32, kind: HwEncoderKind) -> Result<Self> {
        // H.264 requires even width/height
        let w = (width & !1).max(32);
        let h = (height & !1).max(32);
        let fps_s = fps.clamp(10, 60).to_string();
        let size_s = format!("{}x{}", w, h);
        let clamped_br = bitrate_kbps.clamp(1500, 45_000);
        let br_s = format!("{}k", clamped_br);
        let max_s = format!("{}k", (clamped_br * 3 / 2).clamp(2500, 60_000));

        let mut cmd = hidden_ffmpeg_command().context("trusted ffmpeg binary not found")?;
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        if kind == HwEncoderKind::Vaapi {
            cmd.args(["-vaapi_device", "/dev/dri/renderD128"]);
        }
        cmd.args([
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            &size_s,
            "-r",
            &fps_s,
            "-i",
            "pipe:0",
            "-an",
        ]);
        if kind == HwEncoderKind::Vaapi {
            cmd.args(["-vf", "format=nv12,hwupload"]);
        } else {
            cmd.args(["-pix_fmt", "yuv420p"]);
        }
        cmd.args([
            "-c:v",
            kind.ffmpeg_codec(),
            "-bf",
            "0",
            "-g",
            &fps_s,
            "-b:v",
            &br_s,
            "-maxrate",
            &max_s,
            "-bufsize",
            &br_s,
        ]);

        match kind {
            HwEncoderKind::Nvenc => {
                cmd.args([
                    "-preset",
                    "p1",
                    "-tune",
                    "ull",
                    "-zerolatency",
                    "1",
                    "-forced-idr",
                    "1",
                    "-repeat-headers",
                    "1",
                ]);
            }
            HwEncoderKind::Amf => {
                cmd.args([
                    "-usage",
                    "ultralowlatency",
                    "-profile",
                    "constrained_baseline",
                    "-rc",
                    "cbr",
                    "-forced_idr",
                    "1",
                    "-preanalysis",
                    "0",
                ]);
            }
            HwEncoderKind::Qsv => {
                cmd.args([
                    "-preset",
                    "veryfast",
                    "-low_delay_brc",
                    "1",
                    "-forced_idr",
                    "1",
                ]);
            }
            HwEncoderKind::Mf => {
                cmd.args(["-rate_control", "cbr", "-scenario", "live_streaming"]);
            }
            HwEncoderKind::Libx264 => {
                cmd.args([
                    "-preset",
                    "ultrafast",
                    "-tune",
                    "zerolatency",
                    "-profile:v",
                    "baseline",
                    "-x264-params",
                    "repeat-headers=1:sliced-threads=0",
                ]);
            }
            HwEncoderKind::VideoToolbox => {
                cmd.args(["-realtime", "true", "-allow_sw", "1"]);
            }
            HwEncoderKind::Vaapi => {}
        }

        // Universal bitstream filter: insert AUD + prepend SPS/PPS on every keyframe so our
        // Annex-B splitter flushes each frame immediately without waiting for the next frame!
        cmd.args([
            "-bsf:v",
            "h264_metadata=aud=insert,dump_extra=freq=keyframe",
            "-f",
            "h264",
            "pipe:1",
        ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd.spawn().context("spawn ffmpeg h264 encoder")?;
        let stdin = child.stdin.take().context("ffmpeg stdin")?;
        let mut stdout = child.stdout.take().context("ffmpeg stdout")?;

        let queue = Arc::new(H264UnitQueue::new());
        let q_reader = Arc::clone(&queue);
        std::thread::spawn(move || {
            let mut buf = [0u8; 65536];
            let mut acc: Vec<u8> = Vec::with_capacity(128 * 1024);
            let mut last_sps: Vec<u8> = Vec::new();
            let mut last_pps: Vec<u8> = Vec::new();

            const MAX_ANNEX_B_ACC: usize = 16 * 1024 * 1024;
            loop {
                match stdout.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if acc.len().saturating_add(n) > MAX_ANNEX_B_ACC {
                            acc.clear();
                        }
                        acc.extend_from_slice(&buf[..n]);
                        let mut batch_unit: Vec<u8> = Vec::new();
                        let mut batch_key = false;
                        let flush_batch = |unit: &mut Vec<u8>, is_key: &mut bool| {
                            if !unit.is_empty() {
                                q_reader.push(EncodedH264Unit {
                                    bytes: std::mem::take(unit),
                                    is_keyframe: *is_key,
                                });
                                *is_key = false;
                            }
                        };
                        for nal in drain_annex_b_nals(&mut acc) {
                            let nal_type = annex_b_nal_type(&nal);
                            match nal_type {
                                7 => {
                                    flush_batch(&mut batch_unit, &mut batch_key);
                                    last_sps = nal;
                                }
                                8 => {
                                    last_pps = nal;
                                }
                                9 => {
                                    // Access Unit Delimiter marks frame boundary
                                    flush_batch(&mut batch_unit, &mut batch_key);
                                }
                                5 => {
                                    if !batch_unit.is_empty() && !batch_key {
                                        flush_batch(&mut batch_unit, &mut batch_key);
                                    }
                                    if batch_unit.is_empty() {
                                        // IDR keyframe: ALWAYS prepend cached SPS + PPS for instant WebCodecs recovery
                                        batch_unit.extend_from_slice(&last_sps);
                                        batch_unit.extend_from_slice(&last_pps);
                                    }
                                    batch_unit.extend_from_slice(&nal);
                                    batch_key = true;
                                }
                                1 => {
                                    if !batch_unit.is_empty() && batch_key {
                                        flush_batch(&mut batch_unit, &mut batch_key);
                                    }
                                    // Group consecutive delta slices emitted in the same read into one Access Unit
                                    batch_unit.extend_from_slice(&nal);
                                }
                                _ => {}
                            }
                        }
                        flush_batch(&mut batch_unit, &mut batch_key);
                    }
                }
            }
            q_reader.close();
        });

        Ok(Self {
            width: w,
            height: h,
            bitrate_kbps: clamped_br,
            kind,
            child,
            stdin,
            queue,
        })
    }

    /// Push a raw RGB24 frame matching `(self.width, self.height)` and drain any ready Annex-B units.
    pub fn push_rgb_frame(&mut self, rgb_bytes: &[u8]) -> Result<Vec<EncodedH264Unit>> {
        let expected = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(3);
        if rgb_bytes.len() != expected {
            anyhow::bail!("unexpected rgb buffer size {} != {}", rgb_bytes.len(), expected);
        }
        let mut out = Vec::new();
        // Drain any already-ready units BEFORE writing stdin
        self.queue.drain_now(&mut out);

        self.stdin.write_all(rgb_bytes)?;
        self.stdin.flush()?;

        // Briefly wait up to 6ms for the zero-latency encoder to emit the frame we just pushed,
        // avoiding a 1-frame pipeline stall and preventing redundant JPEG fallback encodes.
        self.queue
            .drain_wait(std::time::Duration::from_millis(6), &mut out);
        Ok(out)
    }
}

impl Drop for H264StreamEncoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Extract completed Annex-B NAL units (`00 00 00 01` or `00 00 01`) from a streaming byte buffer.
pub fn drain_annex_b_nals(buf: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 < buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 0 && buf[i + 3] == 1 {
            starts.push(i);
            i += 4;
        } else if buf[i] == 0 && buf[i + 1] == 0 && buf[i + 2] == 1 {
            starts.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    if starts.len() < 2 {
        return Vec::new();
    }
    let mut nals = Vec::with_capacity(starts.len() - 1);
    for w in starts.windows(2) {
        nals.push(buf[w[0]..w[1]].to_vec());
    }
    let last_start = *starts.last().unwrap();
    let rem_len = buf.len() - last_start;
    buf.copy_within(last_start.., 0);
    buf.truncate(rem_len);
    nals
}

pub fn annex_b_nal_type(nal: &[u8]) -> u8 {
    if nal.len() >= 5 && nal[0] == 0 && nal[1] == 0 && nal[2] == 0 && nal[3] == 1 {
        nal[4] & 0x1F
    } else if nal.len() >= 4 && nal[0] == 0 && nal[1] == 0 && nal[2] == 1 {
        nal[3] & 0x1F
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_annex_b_nal_splitter() {
        let mut stream = Vec::new();
        // SPS (type 7)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E]);
        // PPS (type 8)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80]);
        // IDR (type 5)
        stream.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84]);
        // Next frame start marker
        stream.extend_from_slice(&[0, 0, 0, 1, 0x41, 0x9A]);

        let nals = drain_annex_b_nals(&mut stream);
        assert_eq!(nals.len(), 3);
        assert_eq!(annex_b_nal_type(&nals[0]), 7);
        assert_eq!(annex_b_nal_type(&nals[1]), 8);
        assert_eq!(annex_b_nal_type(&nals[2]), 5);
        assert_eq!(annex_b_nal_type(&stream), 1);
    }
}
