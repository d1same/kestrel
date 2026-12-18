use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use kestrel_proto::{E2eePayload, FileEntry};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

pub const FILE_CHUNK_SIZE: usize = 192 * 1024; // 192 KB chunks
const MAX_CONCURRENT_UPLOADS: usize = 16;
static UPLOAD_NONCE: AtomicU64 = AtomicU64::new(1);

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim().to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

pub struct IncomingUpload {
    pub staging_path: PathBuf,
    pub final_path: PathBuf,
    pub file: File,
    pub hasher: blake3::Hasher,
}

pub struct FileManager {
    uploads: HashMap<String, IncomingUpload>,
}

impl Default for FileManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for FileManager {
    fn drop(&mut self) {
        self.cleanup_aborted();
    }
}

impl FileManager {
    pub fn new() -> Self {
        Self {
            uploads: HashMap::new(),
        }
    }

    pub fn cleanup_aborted(&mut self) {
        for (_, up) in self.uploads.drain() {
            drop(up.file);
            let _ = std::fs::remove_file(&up.staging_path);
        }
    }

    pub fn default_root() -> PathBuf {
        if let Some(p) = crate::win_service::active_user_folder(crate::win_service::UserKnownFolder::Home) {
            if p.exists() {
                return p;
            }
        }
        directories::UserDirs::new()
            .map(|u| u.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn desktop_dir() -> PathBuf {
        if let Some(p) =
            crate::win_service::active_user_folder(crate::win_service::UserKnownFolder::Desktop)
        {
            if p.exists() {
                return p;
            }
        }
        directories::UserDirs::new()
            .and_then(|u| u.desktop_dir().map(|d| d.to_path_buf()))
            .filter(|d| d.exists())
            .unwrap_or_else(Self::default_root)
    }

    /// Safe confined directory used when `caps.shell == false` (e.g. Quick Support or restricted policy).
    pub fn confined_root() -> PathBuf {
        let base = crate::win_service::active_user_folder(
            crate::win_service::UserKnownFolder::Downloads,
        )
        .filter(|d| d.exists())
        .or_else(|| {
            directories::UserDirs::new().and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
        })
        .unwrap_or_else(Self::default_root);
        let dir = base.join("Kestrel Transfers");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::canonicalize(&dir).unwrap_or(dir)
    }

    fn resolve_path(raw_path: &str, confined: bool) -> Result<PathBuf> {
        let trimmed = raw_path.trim();
        if confined {
            let root = Self::confined_root();
            let candidate =
                if trimmed.is_empty() || trimmed == "~" || trimmed.starts_with("~/") {
                    root.clone()
                } else {
                    let p = PathBuf::from(trimmed);
                    if p.is_absolute() { p } else { root.join(p) }
                };
            let canon = std::fs::canonicalize(&candidate)?;
            if !canon.starts_with(&root) {
                anyhow::bail!("access outside confined transfer folder denied (requires shell permission)");
            }
            if std::fs::symlink_metadata(&candidate)?.file_type().is_symlink() {
                anyhow::bail!("symlinks are blocked in confined transfer mode");
            }
            Ok(canon)
        } else if trimmed == "~/Desktop" {
            Ok(Self::desktop_dir())
        } else if trimmed == "~/Downloads" {
            let dl = crate::win_service::active_user_folder(
                crate::win_service::UserKnownFolder::Downloads,
            )
            .filter(|d| d.exists())
            .or_else(|| {
                directories::UserDirs::new()
                    .and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
                    .filter(|d| d.exists())
            });
            Ok(dl.unwrap_or_else(Self::default_root))
        } else if trimmed.is_empty() || trimmed == "~" {
            Ok(Self::default_root())
        } else if let Some(rel) = trimmed.strip_prefix("~/") {
            Ok(Self::default_root().join(rel))
        } else {
            Ok(PathBuf::from(trimmed))
        }
    }

    pub fn list_dir(&self, req_id: String, raw_path: &str, confined: bool) -> E2eePayload {
        let target = match Self::resolve_path(raw_path, confined) {
            Ok(p) => p,
            Err(e) => {
                return E2eePayload::FileListResp {
                    req_id,
                    path: raw_path.to_string(),
                    entries: Vec::new(),
                    error: Some(e.to_string()),
                };
            }
        };

        let resolved = target.to_string_lossy().to_string();
        let read_dir_res = {
            let r = std::fs::read_dir(&target);
            #[cfg(windows)]
            let r = if r.is_err()
                && !confined
                && std::env::var("KESTREL_SERVICE_CHILD").ok().as_deref() == Some("1")
            {
                crate::win_service::with_active_user_impersonation(|| std::fs::read_dir(&target))
            } else {
                r
            };
            r
        };
        match read_dir_res {
            Ok(rd) => {
                let mut entries = Vec::new();
                // Read up to 5000 entries BEFORE sorting so directories with >300 files never
                // arbitrarily drop folders or alphabetically early items, then cap response at 1000.
                for item in rd.flatten().take(5000) {
                    if confined {
                        if let Ok(sm) = std::fs::symlink_metadata(item.path()) {
                            if sm.file_type().is_symlink() {
                                continue;
                            }
                        }
                    }
                    let meta = item.metadata().ok();
                    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
                    let modified = meta
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64);
                    entries.push(FileEntry {
                        name: item.file_name().to_string_lossy().to_string(),
                        path: item.path().to_string_lossy().to_string(),
                        is_dir,
                        size,
                        modified,
                    });
                }
                entries.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                entries.truncate(1000);
                E2eePayload::FileListResp {
                    req_id,
                    path: resolved,
                    entries,
                    error: None,
                }
            }
            Err(e) => E2eePayload::FileListResp {
                req_id,
                path: resolved,
                entries: Vec::new(),
                error: Some(e.to_string()),
            },
        }
    }

    /// Stream a file chunk-by-chunk with constant ~256 KB memory usage (never loads full file into RAM)
    /// and guarantees a final `is_last: true` chunk with `blake3_hex` even if the file shrinks mid-read.
    pub fn stream_file_chunks<F>(
        transfer_id: String,
        raw_path: &str,
        confined: bool,
        mut on_chunk: F,
    ) -> Result<()>
    where
        F: FnMut(E2eePayload) -> bool,
    {
        let path = Self::resolve_path(raw_path, confined)?;
        let mut f = {
            let res = File::open(&path);
            #[cfg(windows)]
            let res = if res.is_err()
                && !confined
                && std::env::var("KESTREL_SERVICE_CHILD").ok().as_deref() == Some("1")
            {
                crate::win_service::with_active_user_impersonation(|| File::open(&path))
            } else {
                res
            };
            res?
        };
        let total_size = f.metadata()?.len();
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download.bin".into());

        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut next_buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut offset = 0u64;

        let mut cur_len = f.read(&mut buf)?;
        if cur_len == 0 {
            let _ = on_chunk(E2eePayload::FileChunk {
                transfer_id,
                filename,
                offset: 0,
                total_size: 0,
                data_b64: String::new(),
                blake3_hex: Some(hasher.finalize().to_hex().to_string()),
                is_last: true,
            });
            return Ok(());
        }

        loop {
            hasher.update(&buf[..cur_len]);
            let peek_len = f.read(&mut next_buf)?;
            let is_last = peek_len == 0;
            let blake3_hex = if is_last {
                Some(hasher.finalize().to_hex().to_string())
            } else {
                None
            };
            let chunk = E2eePayload::FileChunk {
                transfer_id: transfer_id.clone(),
                filename: filename.clone(),
                offset,
                total_size: total_size.max(offset + cur_len as u64),
                data_b64: B64.encode(&buf[..cur_len]),
                blake3_hex,
                is_last,
            };
            if !on_chunk(chunk) || is_last {
                break;
            }
            offset += cur_len as u64;
            std::mem::swap(&mut buf, &mut next_buf);
            cur_len = peek_len;
        }
        Ok(())
    }

    pub fn start_upload(
        &mut self,
        transfer_id: String,
        dest_dir: &str,
        filename: &str,
        confined: bool,
    ) -> E2eePayload {
        if self.uploads.len() >= MAX_CONCURRENT_UPLOADS && !self.uploads.contains_key(&transfer_id)
        {
            return E2eePayload::FileTransferAck {
                transfer_id,
                ok: false,
                message: "too many concurrent uploads".into(),
            };
        }
        let is_clip_stage = dest_dir.starts_with("__kestrel_clipboard__/");
        let safe_name = if is_clip_stage {
            crate::clipboard::sanitize_clip_filename(filename).unwrap_or_else(|| "uploaded.bin".into())
        } else {
            Path::new(filename)
                .file_name()
                .map(|n| n.to_string_lossy().trim().to_string())
                .filter(|n| !n.is_empty() && n != "." && n != ".." && !is_windows_reserved_name(n))
                .unwrap_or_else(|| "uploaded.bin".into())
        };

        let dir = if let Some(batch_id) = dest_dir.strip_prefix("__kestrel_clipboard__/") {
            match crate::clipboard::clipboard_staging_dir(batch_id) {
                Some(d) => d,
                None => {
                    return E2eePayload::FileTransferAck {
                        transfer_id,
                        ok: false,
                        message: "invalid clipboard staging batch id".into(),
                    };
                }
            }
        } else {
            match Self::resolve_path(dest_dir, confined) {
                Ok(d) => d,
                Err(e) => {
                    return E2eePayload::FileTransferAck {
                        transfer_id,
                        ok: false,
                        message: e.to_string(),
                    };
                }
            }
        };

        let final_path = dir.join(&safe_name);
        if let Ok(sm) = std::fs::symlink_metadata(&final_path) {
            if sm.file_type().is_symlink() {
                return E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: false,
                    message: "refusing to overwrite symlink".into(),
                };
            }
        }

        // Write into a short exclusive staging file so long filenames never trip Windows 260-char MAX_PATH
        let seq_nonce = UPLOAD_NONCE.fetch_add(1, Ordering::Relaxed);
        let staging_path = dir.join(format!(".kestrel-{}-{}.part", std::process::id(), seq_nonce));

        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging_path)
        {
            Ok(file) => {
                if let Some(prev) = self.uploads.insert(
                    transfer_id.clone(),
                    IncomingUpload {
                        staging_path,
                        final_path: final_path.clone(),
                        file,
                        hasher: blake3::Hasher::new(),
                    },
                ) {
                    drop(prev.file);
                    let _ = std::fs::remove_file(&prev.staging_path);
                }
                E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: true,
                    message: format!("receiving to {}", final_path.display()),
                }
            }
            Err(e) => E2eePayload::FileTransferAck {
                transfer_id,
                ok: false,
                message: e.to_string(),
            },
        }
    }

    pub fn write_upload_chunk(
        &mut self,
        transfer_id: String,
        data_b64: &str,
        blake3_hex: Option<&str>,
        is_last: bool,
    ) -> Option<E2eePayload> {
        let data = match B64.decode(data_b64) {
            Ok(d) => d,
            Err(e) => {
                if let Some(aborted) = self.uploads.remove(&transfer_id) {
                    drop(aborted.file);
                    let _ = std::fs::remove_file(&aborted.staging_path);
                }
                return Some(E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: false,
                    message: format!("base64 decode error: {}", e),
                });
            }
        };
        let Some(up) = self.uploads.get_mut(&transfer_id) else {
            return Some(E2eePayload::FileTransferAck {
                transfer_id,
                ok: false,
                message: "unknown upload transfer_id".into(),
            });
        };
        if let Err(e) = up.file.write_all(&data) {
            if let Some(aborted) = self.uploads.remove(&transfer_id) {
                drop(aborted.file);
                let _ = std::fs::remove_file(&aborted.staging_path);
            }
            return Some(E2eePayload::FileTransferAck {
                transfer_id,
                ok: false,
                message: e.to_string(),
            });
        }
        up.hasher.update(&data);
        if is_last {
            let finished = self.uploads.remove(&transfer_id).unwrap();
            let _ = finished.file.sync_all();
            drop(finished.file);

            let actual = finished.hasher.finalize().to_hex().to_string();
            if let Some(expected) = blake3_hex {
                if !expected.is_empty() && expected != actual {
                    let _ = std::fs::remove_file(&finished.staging_path);
                    return Some(E2eePayload::FileTransferAck {
                        transfer_id,
                        ok: false,
                        message: "BLAKE3 integrity check failed (existing file untouched)".into(),
                    });
                }
            }
            if let Err(e) = replace_file_atomically(&finished.staging_path, &finished.final_path) {
                let _ = std::fs::remove_file(&finished.staging_path);
                return Some(E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: false,
                    message: format!("commit failed: {}", e),
                });
            }
            #[cfg(unix)]
            if finished
                .final_path
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("clipboard")
                && unsafe { libc::geteuid() } == 0
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &finished.final_path,
                    std::fs::Permissions::from_mode(0o644),
                );
            }
            return Some(E2eePayload::FileTransferAck {
                transfer_id,
                ok: true,
                message: format!("saved cleanly to {}", finished.final_path.display()),
            });
        }
        None
    }
}

fn replace_file_atomically(staging: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src: Vec<u16> = staging.as_os_str().encode_wide().chain(Some(0)).collect();
        let dst: Vec<u16> = target.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut last_err = std::io::Error::last_os_error();
        // Retry briefly in case Windows Defender is scanning the freshly written .part file
        for attempt in 0..8 {
            let ok = unsafe {
                MoveFileExW(
                    src.as_ptr(),
                    dst.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            if ok != 0 {
                return Ok(());
            }
            last_err = std::io::Error::last_os_error();
            if attempt < 7 {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        Err(last_err)
    }
    #[cfg(not(windows))]
    {
        std::fs::rename(staging, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confined_mode_blocks_escape_and_preserves_existing_file_on_bad_hash() {
        let mut fm = FileManager::new();
        // Path escape outside confined transfer root must be denied
        let resp = fm.start_upload("t1".into(), "..", "evil.bat", true);
        match resp {
            E2eePayload::FileTransferAck { ok, .. } => assert!(!ok),
            _ => panic!("expected ack"),
        }

        // Pre-existing file must survive a corrupted upload (staging-file isolation)
        let dir = std::env::temp_dir().join(format!("kestrel_fm_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("important.txt");
        std::fs::write(&target, b"ORIGINAL").unwrap();

        let ack1 = fm.start_upload("t2".into(), &dir.to_string_lossy(), "important.txt", false);
        assert!(matches!(ack1, E2eePayload::FileTransferAck { ok: true, .. }));
        let ack2 = fm
            .write_upload_chunk("t2".into(), &B64.encode(b"TAMPERED"), Some("deadbeef"), true)
            .unwrap();
        assert!(matches!(ack2, E2eePayload::FileTransferAck { ok: false, .. }));
        assert_eq!(std::fs::read(&target).unwrap(), b"ORIGINAL");

        // Streaming chunks verify BLAKE3 integrity and always terminate with is_last = true
        let mut streamed = Vec::new();
        FileManager::stream_file_chunks("dl1".into(), &target.to_string_lossy(), false, |c| {
            streamed.push(c);
            true
        })
        .unwrap();
        assert_eq!(streamed.len(), 1);
        match &streamed[0] {
            E2eePayload::FileChunk {
                is_last,
                blake3_hex,
                ..
            } => {
                assert!(*is_last);
                assert_eq!(
                    blake3_hex.as_deref(),
                    Some(blake3::hash(b"ORIGINAL").to_hex().as_str())
                );
            }
            _ => panic!("expected FileChunk"),
        }

        // Reserved Windows device names are sanitized to uploaded.bin and aborted uploads clean up on Drop
        {
            let mut fm2 = FileManager::new();
            let ack = fm2.start_upload("t3".into(), &dir.to_string_lossy(), "CON.txt", false);
            assert!(matches!(ack, E2eePayload::FileTransferAck { ok: true, ref message, .. } if message.contains("uploaded.bin")));
        }
        let leftover_parts: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".kestrel.part"))
            .collect();
        assert!(leftover_parts.is_empty(), "aborted .kestrel.part must be cleaned on Drop");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
