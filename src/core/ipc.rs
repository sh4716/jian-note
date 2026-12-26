//! Pure-local single-instance IPC (zero network/TCP sockets):
//! - Linux: Unix Domain Socket ($XDG_RUNTIME_DIR or /tmp)
//! - Windows: Win32 Named Pipe (\\.\pipe\xinchuang-note-ipc-<hash>)

use crate::core::app_info::normalize_path;
use sha2::{Digest, Sha256};
use std::env;
use std::path::Path;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCommand {
    Toggle,
    Show,
    Quit,
}

impl IpcCommand {
    pub fn as_wire(&self) -> &'static str {
        match self {
            IpcCommand::Toggle => "TOGGLE",
            IpcCommand::Show => "SHOW",
            IpcCommand::Quit => "QUIT",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "TOGGLE" => Some(IpcCommand::Toggle),
            "SHOW" => Some(IpcCommand::Show),
            "QUIT" => Some(IpcCommand::Quit),
            _ => None,
        }
    }
}

/// Deterministic IPC server name scoped to user + data_dir.
pub fn build_ipc_server_name(data_dir: &Path) -> String {
    let user = env::var("USERNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| env::var("USER").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "default".to_string());
    let resolved = normalize_path(data_dir);
    let mut h = Sha256::new();
    h.update(format!("{user}:{}", resolved.display()).as_bytes());
    let digest = hex::encode(h.finalize());
    format!("xinchuang-note-ipc-{}", &digest[..12])
}

// =========================================================================
// Linux implementation (Unix Domain Socket)
// =========================================================================
#[cfg(unix)]
mod imp {
    use super::*;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    fn socket_path(server_name: &str) -> PathBuf {
        if let Ok(rt) = env::var("XDG_RUNTIME_DIR")
            && !rt.is_empty()
        {
            let p = PathBuf::from(rt);
            if p.is_dir() {
                return p.join(format!("{server_name}.sock"));
            }
        }
        PathBuf::from("/tmp").join(format!("{server_name}.sock"))
    }

    pub fn send_ipc_command(server_name: &str, cmd: IpcCommand) -> bool {
        let path = socket_path(server_name);
        let Ok(mut stream) = UnixStream::connect(&path) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
        if stream
            .write_all(format!("{}\n", cmd.as_wire()).as_bytes())
            .is_err()
        {
            return false;
        }
        let _ = stream.flush();
        let mut buf = [0u8; 32];
        let _ = stream.read(&mut buf);
        true
    }

    pub struct IpcServerGuard {
        path: PathBuf,
        stop: Arc<AtomicBool>,
    }

    impl Drop for IpcServerGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = UnixStream::connect(&self.path);
            let _ = fs::remove_file(&self.path);
        }
    }

    pub fn start_ipc_server(
        server_name: &str,
        tx: mpsc::UnboundedSender<IpcCommand>,
    ) -> Option<IpcServerGuard> {
        let path = socket_path(server_name);
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).ok()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_cl = stop.clone();
        std::thread::Builder::new()
            .name("ipc-server".to_string())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    if stop_cl.load(Ordering::SeqCst) {
                        break;
                    }
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                    let mut buf = [0u8; 128];
                    if let Ok(n) = stream.read(&mut buf)
                        && n > 0
                    {
                        let raw = String::from_utf8_lossy(&buf[..n]);
                        let _ = stream.write_all(b"OK\n");
                        let _ = stream.flush();
                        if let Some(cmd) = IpcCommand::from_wire(&raw) {
                            let _ = tx.send(cmd);
                        }
                    }
                }
            })
            .ok()?;
        Some(IpcServerGuard { path, stop })
    }
}

// =========================================================================
// Windows implementation (Win32 Named Pipe, zero TCP sockets)
// =========================================================================
#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
        ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn pipe_name(server_name: &str) -> String {
        format!(r"\\.\pipe\{server_name}")
    }

    pub fn send_ipc_command(server_name: &str, cmd: IpcCommand) -> bool {
        let wide = to_wide(&pipe_name(server_name));
        unsafe {
            let _ = WaitNamedPipeW(wide.as_ptr(), 350);
            let h = CreateFileW(
                wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                return false;
            }
            let payload = format!("{}\n", cmd.as_wire());
            let mut written = 0u32;
            let ok = WriteFile(
                h,
                payload.as_ptr(),
                payload.len() as u32,
                &mut written,
                std::ptr::null_mut(),
            );
            if ok != 0 {
                let mut ack = [0u8; 32];
                let mut read = 0u32;
                let _ = ReadFile(
                    h,
                    ack.as_mut_ptr(),
                    ack.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                );
            }
            CloseHandle(h);
            ok != 0
        }
    }

    pub struct IpcServerGuard {
        pname: String,
        stop: Arc<AtomicBool>,
    }

    impl Drop for IpcServerGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let wide = to_wide(&self.pname);
            unsafe {
                let h = CreateFileW(
                    wide.as_ptr(),
                    FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                );
                if h != INVALID_HANDLE_VALUE {
                    CloseHandle(h);
                }
            }
        }
    }

    pub fn start_ipc_server(
        server_name: &str,
        tx: mpsc::UnboundedSender<IpcCommand>,
    ) -> Option<IpcServerGuard> {
        let pname = pipe_name(server_name);
        let pname_cl = pname.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_cl = stop.clone();
        std::thread::Builder::new()
            .name("ipc-server".to_string())
            .spawn(move || {
                let wide = to_wide(&pname_cl);
                while !stop_cl.load(Ordering::SeqCst) {
                    unsafe {
                        let pipe = CreateNamedPipeW(
                            wide.as_ptr(),
                            PIPE_ACCESS_DUPLEX,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            PIPE_UNLIMITED_INSTANCES,
                            512,
                            512,
                            0,
                            std::ptr::null(),
                        );
                        if pipe == INVALID_HANDLE_VALUE {
                            std::thread::sleep(std::time::Duration::from_millis(200));
                            continue;
                        }
                        let connected = ConnectNamedPipe(pipe, std::ptr::null_mut());
                        let err = windows_sys::Win32::Foundation::GetLastError();
                        if stop_cl.load(Ordering::SeqCst) {
                            DisconnectNamedPipe(pipe);
                            CloseHandle(pipe);
                            break;
                        }
                        if connected != 0 || err == 535 {
                            let mut buf = [0u8; 128];
                            let mut read = 0u32;
                            if ReadFile(
                                pipe,
                                buf.as_mut_ptr(),
                                buf.len() as u32,
                                &mut read,
                                std::ptr::null_mut(),
                            ) != 0
                                && read > 0
                            {
                                let raw = String::from_utf8_lossy(&buf[..read as usize]);
                                let ack = b"OK\n";
                                let mut written = 0u32;
                                let _ = WriteFile(
                                    pipe,
                                    ack.as_ptr(),
                                    ack.len() as u32,
                                    &mut written,
                                    std::ptr::null_mut(),
                                );
                                if let Some(cmd) = IpcCommand::from_wire(&raw) {
                                    let _ = tx.send(cmd);
                                }
                            }
                            DisconnectNamedPipe(pipe);
                        }
                        CloseHandle(pipe);
                    }
                }
            })
            .ok()?;
        Some(IpcServerGuard { pname, stop })
    }
}

pub use imp::{IpcServerGuard, send_ipc_command, start_ipc_server};
