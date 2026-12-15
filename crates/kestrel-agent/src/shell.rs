use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use kestrel_proto::E2eePayload;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use tokio::sync::mpsc;

const MAX_SHELLS: usize = 8;

pub struct PtyHandle {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
}

impl Drop for PtyHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct ShellManager {
    shells: HashMap<String, PtyHandle>,
}

impl Default for ShellManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellManager {
    pub fn new() -> Self {
        Self {
            shells: HashMap::new(),
        }
    }

    pub fn open_shell(
        &mut self,
        shell_id: String,
        cols: u16,
        rows: u16,
        out_tx: mpsc::Sender<E2eePayload>,
    ) -> Result<()> {
        // Prune exited shells first so typing `exit` never permanently consumes MAX_SHELLS slots
        self.shells
            .retain(|_, h| !matches!(h.child.try_wait(), Ok(Some(_))));

        if self.shells.len() >= MAX_SHELLS && !self.shells.contains_key(&shell_id) {
            anyhow::bail!("maximum concurrent shells ({}) reached", MAX_SHELLS);
        }
        // Cleanly terminate any previous shell using the same ID
        self.shells.remove(&shell_id);

        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows: rows.max(10),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        })?;

        #[cfg(target_os = "windows")]
        let cmd = CommandBuilder::new("powershell.exe");
        #[cfg(not(target_os = "windows"))]
        let cmd = {
            let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
            CommandBuilder::new(sh)
        };

        let child = pair.slave.spawn_command(cmd)?;
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let sid = shell_id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if out_tx
                            .blocking_send(E2eePayload::ShellOutput {
                                shell_id: sid.clone(),
                                data_b64: B64.encode(&buf[..n]),
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });

        self.shells.insert(
            shell_id,
            PtyHandle {
                master: pair.master,
                writer,
                child,
            },
        );
        Ok(())
    }

    pub fn write_input(&mut self, shell_id: &str, data_b64: &str) {
        if let Some(sh) = self.shells.get_mut(shell_id) {
            if let Ok(bytes) = B64.decode(data_b64) {
                let _ = sh.writer.write_all(&bytes);
                let _ = sh.writer.flush();
            }
        }
    }

    pub fn resize(&mut self, shell_id: &str, cols: u16, rows: u16) {
        if let Some(sh) = self.shells.get_mut(shell_id) {
            let _ = sh.master.resize(PtySize {
                rows: rows.max(5),
                cols: cols.max(10),
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    pub fn close(&mut self, shell_id: &str) {
        self.shells.remove(shell_id);
    }
}
