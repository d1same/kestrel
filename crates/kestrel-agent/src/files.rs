use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use kestrel_proto::{E2eePayload, FileEntry};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const FILE_CHUNK_SIZE: usize = 192 * 1024; // 192 KB chunks

pub struct IncomingUpload {
    pub staging_path: PathBuf,
    pub final_path: PathBuf,
    pub file: File,
    pub hasher: blake3::Hasher,
}

pub struct FileManager {
    uploads: HashMap<String, IncomingUpload>,
}

impl FileManager {
    pub fn new() -> Self {
        Self {
            uploads: HashMap::new(),
        }
    }

    pub fn default_root() -> PathBuf {
        directories::UserDirs::new()
            .map(|u| u.home_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Safe confined directory used when `caps.shell == false` (e.g. Quick Support or restricted policy).
    pub fn confined_root() -> PathBuf {
        let base = directories::UserDirs::new()
            .and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
            .unwrap_or_else(Self::default_root);
        let dir = base.join("Kestrel Transfers");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::canonicalize(&dir).unwrap_or(dir)
    }

    fn resolve_path(raw_path: &str, confined: bool) -> Result<PathBuf> {
        if confined {
            let root = Self::confined_root();
            let candidate = if raw_path.trim().is_empty() || raw_path == "~" {
                root.clone()
            } else {
                let p = PathBuf::from(raw_path);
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
        } else if raw_path.trim().is_empty() || raw_path == "~" {
            Ok(Self::default_root())
        } else {
            Ok(PathBuf::from(raw_path))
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
        match std::fs::read_dir(&target) {
            Ok(rd) => {
                let mut entries = Vec::new();
                for item in rd.flatten().take(300) {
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

    pub fn read_file_chunks(
        &self,
        transfer_id: String,
        raw_path: &str,
        confined: bool,
    ) -> Result<Vec<E2eePayload>> {
        let path = Self::resolve_path(raw_path, confined)?;
        let mut f = File::open(&path)?;
        let total_size = f.metadata()?.len();
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "download.bin".into());

        let mut chunks = Vec::new();
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut offset = 0u64;

        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                if chunks.is_empty() {
                    chunks.push(E2eePayload::FileChunk {
                        transfer_id: transfer_id.clone(),
                        filename: filename.clone(),
                        offset: 0,
                        total_size: 0,
                        data_b64: String::new(),
                        blake3_hex: Some(hasher.finalize().to_hex().to_string()),
                        is_last: true,
                    });
                }
                break;
            }
            hasher.update(&buf[..n]);
            let next_offset = offset + n as u64;
            let is_last = next_offset >= total_size;
            let blake3_hex = if is_last {
                Some(hasher.finalize().to_hex().to_string())
            } else {
                None
            };
            chunks.push(E2eePayload::FileChunk {
                transfer_id: transfer_id.clone(),
                filename: filename.clone(),
                offset,
                total_size,
                data_b64: B64.encode(&buf[..n]),
                blake3_hex,
                is_last,
            });
            offset = next_offset;
            if is_last {
                break;
            }
        }
        Ok(chunks)
    }

    pub fn start_upload(
        &mut self,
        transfer_id: String,
        dest_dir: &str,
        filename: &str,
        confined: bool,
    ) -> E2eePayload {
        let safe_name = Path::new(filename)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty() && n != "." && n != "..")
            .unwrap_or_else(|| "uploaded.bin".into());

        let dir = match Self::resolve_path(dest_dir, confined) {
            Ok(d) => d,
            Err(e) => {
                return E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: false,
                    message: e.to_string(),
                };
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

        // Write into an exclusive staging file first so pre-existing files are never truncated/deleted on BLAKE3 failure
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let staging_path = dir.join(format!(".{}.{}.kestrel.part", safe_name, nonce));

        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&staging_path)
        {
            Ok(file) => {
                self.uploads.insert(
                    transfer_id.clone(),
                    IncomingUpload {
                        staging_path,
                        final_path: final_path.clone(),
                        file,
                        hasher: blake3::Hasher::new(),
                    },
                );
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
            if let Err(e) = std::fs::rename(&finished.staging_path, &finished.final_path) {
                // On Windows rename cannot overwrite existing file; replace safely after verification
                let _ = std::fs::remove_file(&finished.final_path);
                if let Err(e2) = std::fs::rename(&finished.staging_path, &finished.final_path) {
                    let _ = std::fs::remove_file(&finished.staging_path);
                    return Some(E2eePayload::FileTransferAck {
                        transfer_id,
                        ok: false,
                        message: format!("commit failed: {} / {}", e, e2),
                    });
                }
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

        let _ = std::fs::remove_dir_all(&dir);
    }
}
