use anyhow::{Context, Result};
use async_channel::Sender;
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

#[derive(Debug, Clone)]
pub enum TerminalTarget {
    LocalShell { context: Option<String> },
    PodExec { context: String, namespace: String, pod: String, container: Option<String> },
    PodDebug { context: String, namespace: String, pod: String, container: Option<String> },
    NodeShell { context: String, node: String },
}

struct SpawnSpec {
    program: String,
    args: Vec<String>,
    envs: Vec<(String, String)>,
}

trait PtyController: Send {
    fn resize(&self, rows: u16, cols: u16);
}

pub struct TerminalSession {
    pub id: String,
    pub title: String,
    pub target: TerminalTarget,
    parser: Arc<Mutex<vt100::Parser>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    controller: Mutex<Box<dyn PtyController>>,
}

impl TerminalSession {
    pub fn spawn(
        target: TerminalTarget,
        rows: u16,
        cols: u16,
        wake_tx: Sender<()>,
    ) -> Result<Self> {
        let target_saved = target.clone();
        let (title, primary, fallback) = build_spawn_specs(target);

        let (mut reader, writer, controller) = match spawn_pty(&primary, rows, cols) {
            Ok(res) => res,
            Err(first_err) => {
                if let Some(fb) = fallback {
                    spawn_pty(&fb, rows, cols).with_context(|| {
                        format!("Failed to spawn terminal command (primary error: {first_err:#})")
                    })?
                } else {
                    return Err(first_err).context("Failed to spawn terminal command");
                }
            }
        };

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
            target: target_saved,
            parser,
            writer: Arc::new(Mutex::new(writer)),
            controller: Mutex::new(controller),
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
        if let Ok(ctrl) = self.controller.lock() {
            ctrl.resize(rows, cols);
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

fn build_spawn_specs(target: TerminalTarget) -> (String, SpawnSpec, Option<SpawnSpec>) {
    match target {
        TerminalTarget::LocalShell { context } => {
            let mut envs = vec![("TERM".to_string(), "xterm-256color".to_string())];
            if let Some(ref ctx) = context {
                envs.push(("SKIFF_CONTEXT".to_string(), ctx.clone()));
            }
            let title = context
                .map(|c| format!("Shell · {c}"))
                .unwrap_or_else(|| "Shell".to_string());

            #[cfg(target_os = "windows")]
            let (primary_prog, fallback_prog) = {
                let env_shell = std::env::var("SHELL")
                    .ok()
                    .filter(|s| std::path::Path::new(s.trim()).is_file());
                let primary = env_shell.unwrap_or_else(|| "powershell.exe".to_string());
                let comspec = std::env::var("COMSPEC")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "cmd.exe".to_string());
                (primary, Some(comspec))
            };

            #[cfg(not(target_os = "windows"))]
            let (primary_prog, fallback_prog): (String, Option<String>) = {
                let default_shell = if cfg!(target_os = "macos") {
                    "/bin/zsh"
                } else {
                    "/bin/bash"
                };
                let shell = std::env::var("SHELL")
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_shell.to_string());
                (shell, Some("/bin/sh".to_string()))
            };

            let primary = SpawnSpec {
                program: primary_prog,
                args: Vec::new(),
                envs: envs.clone(),
            };
            let fallback = fallback_prog.map(|program| SpawnSpec {
                program,
                args: Vec::new(),
                envs,
            });
            (title, primary, fallback)
        }
        TerminalTarget::PodExec { context, namespace, pod, container } => {
            let mut args = vec![
                "--context".to_string(),
                context,
                "-n".to_string(),
                namespace,
                "exec".to_string(),
                "-it".to_string(),
                pod.clone(),
            ];
            if let Some(ctr) = container {
                args.push("-c".to_string());
                args.push(ctr);
            }
            args.extend([
                "--".to_string(),
                "sh".to_string(),
                "-c".to_string(),
                "command -v bash >/dev/null 2>&1 && exec bash || exec sh".to_string(),
            ]);
            (
                format!("exec · {pod}"),
                SpawnSpec {
                    program: "kubectl".to_string(),
                    args,
                    envs: vec![("TERM".to_string(), "xterm-256color".to_string())],
                },
                None,
            )
        }
        TerminalTarget::PodDebug { context, namespace, pod, container } => {
            let mut args = vec![
                "--context".to_string(),
                context,
                "-n".to_string(),
                namespace,
                "debug".to_string(),
                "-it".to_string(),
                pod.clone(),
                "--image=busybox".to_string(),
            ];
            if let Some(ctr) = container {
                args.push("--target".to_string());
                args.push(ctr);
            }
            (
                format!("debug · {pod}"),
                SpawnSpec {
                    program: "kubectl".to_string(),
                    args,
                    envs: vec![("TERM".to_string(), "xterm-256color".to_string())],
                },
                None,
            )
        }
        TerminalTarget::NodeShell { context, node } => {
            let args = vec![
                "--context".to_string(),
                context,
                "debug".to_string(),
                format!("node/{node}"),
                "-it".to_string(),
                "--image=busybox".to_string(),
            ];
            (
                format!("node · {node}"),
                SpawnSpec {
                    program: "kubectl".to_string(),
                    args,
                    envs: vec![("TERM".to_string(), "xterm-256color".to_string())],
                },
                None,
            )
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn spawn_pty(
    spec: &SpawnSpec,
    rows: u16,
    cols: u16,
) -> Result<(Box<dyn Read + Send>, Box<dyn Write + Send>, Box<dyn PtyController>)> {
    use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

    struct UnixPtyController {
        master: Box<dyn MasterPty + Send>,
        _child: Box<dyn Child + Send + Sync>,
    }

    impl PtyController for UnixPtyController {
        fn resize(&self, rows: u16, cols: u16) {
            let _ = self.master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
    }

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("Failed to open PTY")?;

    let mut cmd = CommandBuilder::new(&spec.program);
    for arg in &spec.args {
        cmd.arg(arg);
    }
    for (k, v) in &spec.envs {
        cmd.env(k, v);
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .with_context(|| format!("Failed to spawn '{}'", spec.program))?;
    drop(pair.slave);

    let reader = pair.master.try_clone_reader()?;
    let writer = pair.master.take_writer()?;
    Ok((
        reader,
        writer,
        Box::new(UnixPtyController {
            master: pair.master,
            _child: child,
        }),
    ))
}

#[cfg(target_os = "windows")]
fn spawn_pty(
    spec: &SpawnSpec,
    rows: u16,
    cols: u16,
) -> Result<(Box<dyn Read + Send>, Box<dyn Write + Send>, Box<dyn PtyController>)> {
    win_conpty::spawn(spec, rows, cols)
}

#[cfg(target_os = "windows")]
mod win_conpty {
    use super::{PtyController, SpawnSpec};
    use anyhow::{Context, Result, anyhow, bail, ensure};
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};
    use std::fs::File;
    use std::io::{Error as IoError, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use std::{mem, ptr};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, S_OK};
    use windows_sys::Win32::System::Console::{
        COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    };

    struct WinConPty {
        hpc: HPCON,
        process: HANDLE,
    }

    // Win32 handles (HPCON / HANDLE) are process-wide kernel handles safe to send across threads.
    unsafe impl Send for WinConPty {}

    impl PtyController for WinConPty {
        fn resize(&self, rows: u16, cols: u16) {
            let size = COORD {
                X: cols.min(i16::MAX as u16) as i16,
                Y: rows.min(i16::MAX as u16) as i16,
            };
            unsafe {
                let _ = ResizePseudoConsole(self.hpc, size);
            }
        }
    }

    impl Drop for WinConPty {
        fn drop(&mut self) {
            unsafe {
                if !self.process.is_null() && self.process != INVALID_HANDLE_VALUE {
                    let _ = TerminateProcess(self.process, 0);
                    let _ = CloseHandle(self.process);
                }
                if self.hpc != 0 {
                    ClosePseudoConsole(self.hpc);
                }
            }
        }
    }

    struct OwnedHandleGuard(HANDLE);

    impl Drop for OwnedHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct AttrList {
        buf: Vec<u8>,
    }

    impl AttrList {
        fn new_with_conpty(hpc: HPCON) -> Result<Self> {
            let mut size: usize = 0;
            unsafe {
                InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size);
            }
            ensure!(size > 0, "InitializeProcThreadAttributeList returned 0 size");
            let mut buf = vec![0u8; size];
            let ptr_list = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
            let ok = unsafe { InitializeProcThreadAttributeList(ptr_list, 1, 0, &mut size) };
            ensure!(
                ok != 0,
                "InitializeProcThreadAttributeList failed: {}",
                IoError::last_os_error()
            );
            let list = Self { buf };
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                    hpc as *const core::ffi::c_void,
                    mem::size_of::<HPCON>(),
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            ensure!(
                ok != 0,
                "UpdateProcThreadAttribute(PSEUDOCONSOLE) failed: {}",
                IoError::last_os_error()
            );
            Ok(list)
        }

        fn as_mut_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.buf.as_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
        }
    }

    impl Drop for AttrList {
        fn drop(&mut self) {
            unsafe {
                DeleteProcThreadAttributeList(self.as_mut_ptr());
            }
        }
    }

    pub fn spawn(
        spec: &SpawnSpec,
        rows: u16,
        cols: u16,
    ) -> Result<(Box<dyn Read + Send>, Box<dyn Write + Send>, Box<dyn PtyController>)> {
        let mut pty_in_read: HANDLE = ptr::null_mut();
        let mut host_in_write: HANDLE = ptr::null_mut();
        let mut host_out_read: HANDLE = ptr::null_mut();
        let mut pty_out_write: HANDLE = ptr::null_mut();

        unsafe {
            ensure!(
                CreatePipe(&mut pty_in_read, &mut host_in_write, ptr::null(), 0) != 0,
                "CreatePipe(stdin) failed: {}",
                IoError::last_os_error()
            );
        }
        let pty_in_read_guard = OwnedHandleGuard(pty_in_read);
        let host_in_write_guard = OwnedHandleGuard(host_in_write);

        unsafe {
            ensure!(
                CreatePipe(&mut host_out_read, &mut pty_out_write, ptr::null(), 0) != 0,
                "CreatePipe(stdout) failed: {}",
                IoError::last_os_error()
            );
        }
        let host_out_read_guard = OwnedHandleGuard(host_out_read);
        let pty_out_write_guard = OwnedHandleGuard(pty_out_write);

        let coord = COORD {
            X: cols.max(1).min(i16::MAX as u16) as i16,
            Y: rows.max(1).min(i16::MAX as u16) as i16,
        };
        let mut hpc: HPCON = 0;
        let hr = unsafe { CreatePseudoConsole(coord, pty_in_read, pty_out_write, 0, &mut hpc) };
        ensure!(
            hr == S_OK && hpc != 0,
            "CreatePseudoConsole failed: HRESULT 0x{:08x}",
            hr as u32
        );

        // Close the ConPTY-side pipe ends immediately after CreatePseudoConsole duplicates them.
        drop(pty_in_read_guard);
        drop(pty_out_write_guard);

        let attr_list = match AttrList::new_with_conpty(hpc) {
            Ok(l) => l,
            Err(e) => {
                unsafe { ClosePseudoConsole(hpc) };
                return Err(e);
            }
        };

        let mut si: STARTUPINFOEXW = unsafe { mem::zeroed() };
        si.StartupInfo.cb = mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        si.lpAttributeList = attr_list.as_mut_ptr();

        let (exe_w, mut cmdline_w) = build_cmdline(&spec.program, &spec.args)
            .with_context(|| format!("Invalid command line for '{}'", spec.program))?;
        let env_block = build_env_block(&spec.envs);
        let cwd_w = resolve_cwd();

        let mut pi: PROCESS_INFORMATION = unsafe { mem::zeroed() };
        let ok = unsafe {
            CreateProcessW(
                exe_w.as_ptr(),
                cmdline_w.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                env_block.as_ptr() as *const core::ffi::c_void,
                cwd_w.as_ref().map(|v| v.as_ptr()).unwrap_or(ptr::null()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        if ok == 0 {
            let err = IoError::last_os_error();
            unsafe { ClosePseudoConsole(hpc) };
            bail!("CreateProcessW '{}' failed: {}", spec.program, err);
        }

        unsafe {
            if !pi.hThread.is_null() && pi.hThread != INVALID_HANDLE_VALUE {
                let _ = CloseHandle(pi.hThread);
            }
        }

        // Transfer host pipe ownership into std::fs::File
        let read_raw = host_out_read_guard.0;
        let write_raw = host_in_write_guard.0;
        mem::forget(host_out_read_guard);
        mem::forget(host_in_write_guard);

        let reader = unsafe { File::from_raw_handle(read_raw as _) };
        let writer = unsafe { File::from_raw_handle(write_raw as _) };

        Ok((
            Box::new(reader),
            Box::new(writer),
            Box::new(WinConPty {
                hpc,
                process: pi.hProcess,
            }),
        ))
    }

    fn search_path(exe: &OsStr) -> OsString {
        let exe_path = Path::new(exe);
        if exe_path.is_absolute() || exe_path.components().count() > 1 {
            return exe.to_owned();
        }
        if let Some(path_var) = std::env::var_os("PATH") {
            let pathext = std::env::var_os("PATHEXT")
                .unwrap_or_else(|| OsString::from(".COM;.EXE;.BAT;.CMD"));
            for dir in std::env::split_paths(&path_var) {
                if dir.as_os_str().is_empty() {
                    continue;
                }
                let direct = dir.join(exe);
                if direct.is_file() {
                    return direct.into_os_string();
                }
                for ext in std::env::split_paths(&pathext) {
                    if let Some(ext_str) = ext.to_str().and_then(|s| s.strip_prefix('.')) {
                        if !ext_str.is_empty() {
                            let with_ext = dir.join(exe).with_extension(ext_str);
                            if with_ext.is_file() {
                                return with_ext.into_os_string();
                            }
                        }
                    }
                }
            }
        }
        exe.to_owned()
    }

    fn build_cmdline(program: &str, args: &[String]) -> Result<(Vec<u16>, Vec<u16>)> {
        let resolved = search_path(OsStr::new(program));
        if resolved.encode_wide().any(|c| c == 0) {
            return Err(anyhow!("program path contains NUL byte"));
        }
        let mut cmdline: Vec<u16> = Vec::new();
        append_quoted(&resolved, &mut cmdline);

        for arg in args {
            let arg_os = OsStr::new(arg);
            if arg_os.encode_wide().any(|c| c == 0) {
                return Err(anyhow!("argument contains NUL byte"));
            }
            cmdline.push(' ' as u16);
            append_quoted(arg_os, &mut cmdline);
        }
        cmdline.push(0);

        let mut exe_w: Vec<u16> = resolved.encode_wide().collect();
        exe_w.push(0);
        Ok((exe_w, cmdline))
    }

    fn append_quoted(arg: &OsStr, out: &mut Vec<u16>) {
        let wide: Vec<u16> = arg.encode_wide().collect();
        let needs_quotes = wide.is_empty()
            || wide.iter().any(|&c| {
                c == ' ' as u16
                    || c == '\t' as u16
                    || c == '\n' as u16
                    || c == 0x0b
                    || c == '"' as u16
            });
        if !needs_quotes {
            out.extend_from_slice(&wide);
            return;
        }
        out.push('"' as u16);
        let mut backslashes = 0usize;
        for &ch in &wide {
            if ch == '\\' as u16 {
                backslashes += 1;
            } else if ch == '"' as u16 {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\' as u16);
                }
                out.push('"' as u16);
                backslashes = 0;
            } else {
                for _ in 0..backslashes {
                    out.push('\\' as u16);
                }
                backslashes = 0;
                out.push(ch);
            }
        }
        for _ in 0..(backslashes * 2) {
            out.push('\\' as u16);
        }
        out.push('"' as u16);
    }

    fn build_env_block(extra: &[(String, String)]) -> Vec<u16> {
        let mut map: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
        for (k, v) in std::env::vars_os() {
            let key_upper = k.to_string_lossy().to_ascii_uppercase();
            map.insert(key_upper, (k, v));
        }
        for (k, v) in extra {
            let key_upper = k.to_ascii_uppercase();
            map.insert(key_upper, (OsString::from(k), OsString::from(v)));
        }
        let mut block: Vec<u16> = Vec::new();
        for (k, v) in map.values() {
            block.extend(k.encode_wide());
            block.push('=' as u16);
            block.extend(v.encode_wide());
            block.push(0);
        }
        block.push(0);
        block
    }

    fn resolve_cwd() -> Option<Vec<u16>> {
        let dir = std::env::var_os("USERPROFILE")
            .filter(|p| Path::new(p).is_dir())
            .or_else(|| std::env::current_dir().ok().map(|p| p.into_os_string()))?;
        let mut wide: Vec<u16> = dir.encode_wide().collect();
        wide.push(0);
        Some(wide)
    }
}
