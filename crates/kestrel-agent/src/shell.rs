use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use kestrel_proto::E2eePayload;
use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};
use std::collections::HashMap;
use std::io::{Read, Write};
use tokio::sync::mpsc;

pub struct PtyHandle {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
}

pub struct ShellManager {
    shells: HashMap<String, PtyHandle>,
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
        out_tx: mpsc::UnboundedSender<E2eePayload>,
    ) -> Result<()> {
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

        let _child = pair.slave.spawn_command(cmd)?;
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let sid = shell_id.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let _ = out_tx.send(E2eePayload::ShellOutput {
                            shell_id: sid.clone(),
                            data_b64: B64.encode(&buf[..n]),
                        });
                    }
                }
            }
        });

        self.shells.insert(
            shell_id,
            PtyHandle {
                master: pair.master,
                writer,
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
