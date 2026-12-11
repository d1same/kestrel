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
    pub path: PathBuf,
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

    pub fn list_dir(&self, req_id: String, raw_path: &str) -> E2eePayload {
        let target = if raw_path.trim().is_empty() || raw_path == "~" {
            Self::default_root()
        } else {
            PathBuf::from(raw_path)
        };

        let resolved = target.to_string_lossy().to_string();
        match std::fs::read_dir(&target) {
            Ok(rd) => {
                let mut entries = Vec::new();
                for item in rd.flatten().take(300) {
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
                entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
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

    pub fn read_file_chunks(&self, transfer_id: String, raw_path: &str) -> Result<Vec<E2eePayload>> {
        let path = Path::new(raw_path);
        let mut f = File::open(path)?;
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

    pub fn start_upload(&mut self, transfer_id: String, dest_dir: &str, filename: &str) -> E2eePayload {
        // Prevent path traversal in uploaded filename.
        let safe_name = Path::new(filename)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "uploaded.bin".into());
        let dir = if dest_dir.trim().is_empty() || dest_dir == "~" {
            Self::default_root()
        } else {
            PathBuf::from(dest_dir)
        };
        let dest = dir.join(safe_name);
        match OpenOptions::new().create(true).write(true).truncate(true).open(&dest) {
            Ok(file) => {
                self.uploads.insert(
                    transfer_id.clone(),
                    IncomingUpload {
                        path: dest.clone(),
                        file,
                        hasher: blake3::Hasher::new(),
                    },
                );
                E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: true,
                    message: format!("receiving to {}", dest.display()),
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
                self.uploads.remove(&transfer_id);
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
            self.uploads.remove(&transfer_id);
            return Some(E2eePayload::FileTransferAck {
                transfer_id,
                ok: false,
                message: e.to_string(),
            });
        }
        up.hasher.update(&data);
        if is_last {
            let finished = self.uploads.remove(&transfer_id).unwrap();
            let actual = finished.hasher.finalize().to_hex().to_string();
            if let Some(expected) = blake3_hex {
                if !expected.is_empty() && expected != actual {
                    let _ = std::fs::remove_file(&finished.path);
                    return Some(E2eePayload::FileTransferAck {
                        transfer_id,
                        ok: false,
                        message: "BLAKE3 integrity check failed".into(),
                    });
                }
            }
            return Some(E2eePayload::FileTransferAck {
                transfer_id,
                ok: true,
                message: format!("saved cleanly to {}", finished.path.display()),
            });
        }
        None
    }
}
