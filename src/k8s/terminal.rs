use anyhow::{Context, Result};
use async_channel::Sender;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct TerminalCell {
    pub ch: String,
    pub fg: vt100::Color,
    pub bg: vt100::Color,
    pub bold: bool,
    pub inverse: bool,
}

#[derive(Debug, Clone)]
pub struct TerminalSnapshot {
    pub rows: u16,
    pub cols: u16,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub lines: Vec<Vec<TerminalCell>>,
}

pub enum TerminalTarget {
    LocalShell { context: Option<String> },
    PodExec { context: String, namespace: String, pod: String, container: Option<String> },
    NodeShell { context: String, node: String },
}

pub struct TerminalSession {
    pub id: String,
    pub title: String,
    parser: Arc<Mutex<vt100::Parser>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
}

impl TerminalSession {
    pub fn spawn(
        target: TerminalTarget,
        rows: u16,
        cols: u16,
        wake_tx: Sender<()>,
    ) -> Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("Failed to open PTY")?;

        let (title, mut cmd) = match target {
            TerminalTarget::LocalShell { context } => {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
                let mut c = CommandBuilder::new(shell);
                if let Some(ref ctx) = context {
                    c.env("SKIFF_CONTEXT", ctx);
                }
                let t = context
                    .map(|c| format!("Shell · {c}"))
                    .unwrap_or_else(|| "Shell".to_string());
                (t, c)
            }
            TerminalTarget::PodExec { context, namespace, pod, container } => {
                let mut c = CommandBuilder::new("kubectl");
                c.args(["--context", &context, "-n", &namespace, "exec", "-it", &pod]);
                if let Some(ref ctr) = container {
                    c.args(["-c", ctr]);
                }
                c.args([
                    "--",
                    "sh",
                    "-c",
                    "command -v bash >/dev/null 2>&1 && exec bash || exec sh",
                ]);
                (format!("exec · {pod}"), c)
            }
            TerminalTarget::NodeShell { context, node } => {
                let mut c = CommandBuilder::new("kubectl");
                c.args([
                    "--context",
                    &context,
                    "debug",
                    &format!("node/{node}"),
                    "-it",
                    "--image=busybox",
                ]);
                (format!("node · {node}"), c)
            }
        };

        cmd.env("TERM", "xterm-256color");
        let _child = pair
            .slave
            .spawn_command(cmd)
            .context("Failed to spawn terminal command")?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let rows_nz = std::num::NonZeroU16::new(rows.max(1)).unwrap();
        let cols_nz = std::num::NonZeroU16::new(cols.max(1)).unwrap();
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows_nz, cols_nz, 2000)));
        let parser_bg = parser.clone();

        std::thread::Builder::new()
            .name("skiff-pty-reader".to_string())
            .spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut p) = parser_bg.lock() {
                                p.process(&buf[..n]);
                            }
                            let _ = wake_tx.try_send(());
                        }
                        Err(_) => break,
                    }
                }
                let _ = wake_tx.try_send(());
            })?;

        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            title,
            parser,
            writer: Arc::new(Mutex::new(writer)),
            master: Arc::new(Mutex::new(pair.master)),
        })
    }

    pub fn write_bytes(&self, bytes: &[u8]) {
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        let rows = rows.max(4);
        let cols = cols.max(10);
        if let Ok(m) = self.master.lock() {
            let _ = m.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        if let Ok(mut p) = self.parser.lock() {
            let rows_nz = std::num::NonZeroU16::new(rows).unwrap();
            let cols_nz = std::num::NonZeroU16::new(cols).unwrap();
            p.set_size(rows_nz, cols_nz);
        }
    }

    pub fn snapshot(&self) -> TerminalSnapshot {
        let p = self.parser.lock().unwrap();
        let screen = p.screen();
        let (rows_nz, cols_nz) = screen.size();
        let rows = rows_nz.get();
        let cols = cols_nz.get();
        let (cursor_row, cursor_col) = screen.cursor_position();
        let mut lines = Vec::with_capacity(rows as usize);
        for r in 0..rows {
            let mut row_cells = Vec::with_capacity(cols as usize);
            for c in 0..cols {
                if let Some(cell) = screen.cell(r, c) {
                    let ch = cell.contents();
                    row_cells.push(TerminalCell {
                        ch: if ch.is_empty() { " ".to_string() } else { ch.to_string() },
                        fg: cell.fgcolor(),
                        bg: cell.bgcolor(),
                        bold: cell.bold(),
                        inverse: cell.inverse(),
                    });
                } else {
                    row_cells.push(TerminalCell {
                        ch: " ".to_string(),
                        fg: vt100::Color::Default,
                        bg: vt100::Color::Default,
                        bold: false,
                        inverse: false,
                    });
                }
            }
            lines.push(row_cells);
        }
        TerminalSnapshot {
            rows,
            cols,
            cursor_row,
            cursor_col,
            lines,
        }
    }
}
