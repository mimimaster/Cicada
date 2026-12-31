#[cfg(unix)]
use std::fs::{self, File};
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(any(unix, target_os = "windows"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(any(unix, target_os = "windows"))]
use std::sync::Arc;
#[cfg(any(unix, target_os = "windows"))]
use std::thread::{self, JoinHandle};
#[cfg(any(unix, target_os = "windows"))]
use std::time::Duration;

use cpui::Waker;
#[cfg(any(unix, target_os = "windows"))]
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceCommand {
    ShowMainWindow,
}

pub enum AcquireOutcome {
    Primary(SingleInstanceGuard),
    ForwardedToExisting,
}

pub struct SingleInstanceGuard {
    #[cfg(unix)]
    _lock_file: File,
    #[cfg(unix)]
    socket_path: PathBuf,
    #[cfg(unix)]
    listener: Option<std::os::unix::net::UnixListener>,
    #[cfg(unix)]
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    worker: Option<JoinHandle<()>>,

    #[cfg(target_os = "windows")]
    mutex_handle: isize,
    #[cfg(target_os = "windows")]
    pipe_name: String,
    #[cfg(target_os = "windows")]
    stop: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    worker: Option<JoinHandle<()>>,
}

impl SingleInstanceGuard {
    pub fn start_listener<F>(&mut self, on_cmd: F, waker: Waker)
    where
        F: Fn(InstanceCommand) + Send + 'static,
    {
        #[cfg(unix)]
        {
            let Some(listener) = self.listener.take() else {
                return;
            };
            let stop = Arc::clone(&self.stop);
            if let Ok(handle) = thread::Builder::new()
                .name("cicada-ipc".to_string())
                .stack_size(128 * 1024)
                .spawn(move || {
                    use std::io::{Read, Write};
                    while !stop.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((mut stream, _)) => {
                                if stop.load(Ordering::Acquire) {
                                    break;
                                }
                                let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
                                let mut buf = [0u8; 32];
                                if let Ok(n) = stream.read(&mut buf) {
                                    if buf[..n].starts_with(b"show") {
                                        let _ = stream.write_all(b"ok\n");
                                        on_cmd(InstanceCommand::ShowMainWindow);
                                        waker.wake();
                                    }
                                }
                            }
                            Err(_) => {
                                if stop.load(Ordering::Acquire) {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(25));
                            }
                        }
                    }
                })
            {
                self.worker = Some(handle);
            }
        }

        #[cfg(target_os = "windows")]
        {
            if self.worker.is_some() {
                return;
            }
            let pipe_name = self.pipe_name.clone();
            let stop = Arc::clone(&self.stop);
            if let Ok(handle) = thread::Builder::new()
                .name("cicada-ipc".to_string())
                .stack_size(128 * 1024)
                .spawn(move || {
                    win_pipe_server_loop(&pipe_name, &stop, on_cmd, waker);
                })
            {
                self.worker = Some(handle);
            }
        }

        #[cfg(not(any(unix, target_os = "windows")))]
        let _ = (on_cmd, waker);
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            self.stop.store(true, Ordering::Release);
            let _ = std::os::unix::net::UnixStream::connect(&self.socket_path);
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
            let _ = self.listener.take();
            let _ = fs::remove_file(&self.socket_path);
        }

        #[cfg(target_os = "windows")]
        {
            self.stop.store(true, Ordering::Release);
            let _ = win_pipe_send(&self.pipe_name, b"quit\n");
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
            if self.mutex_handle != 0 {
                unsafe {
                    windows_sys::Win32::Foundation::CloseHandle(
                        self.mutex_handle as windows_sys::Win32::Foundation::HANDLE,
                    );
                }
                self.mutex_handle = 0;
            }
        }
    }
}

#[cfg(unix)]
pub fn acquire_single_instance(data_dir: &Path) -> Result<AcquireOutcome, String> {
    use std::io::{Read, Write};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};

    crate::storage::settings::ensure_private_dir(data_dir)?;
    let lock_path = data_dir.join("cicada.lock");
    let lock_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("打开实例锁文件失败: {e}"))?;
    crate::storage::settings::set_private_file(&lock_path);

    let rc = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    let fp = fingerprint(data_dir);
    let uid = unsafe { libc::geteuid() };
    let socket_path = std::env::temp_dir().join(format!("cicada-{uid}-{fp}.sock"));

    if rc != 0 {
        for _ in 0..10 {
            if let Ok(mut s) = UnixStream::connect(&socket_path) {
                let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
                if s.write_all(b"show\n").is_ok() {
                    let mut reply = [0u8; 8];
                    if s.read(&mut reply).is_ok() {
                        return Ok(AcquireOutcome::ForwardedToExisting);
                    }
                }
            }
            thread::sleep(Duration::from_millis(30));
        }
        return Ok(AcquireOutcome::ForwardedToExisting);
    }

    let _ = fs::remove_file(&socket_path);
    let listener =
        UnixListener::bind(&socket_path).map_err(|e| format!("绑定实例通信 socket 失败: {e}"))?;
    Ok(AcquireOutcome::Primary(SingleInstanceGuard {
        _lock_file: lock_file,
        socket_path,
        listener: Some(listener),
        stop: Arc::new(AtomicBool::new(false)),
        worker: None,
    }))
}

#[cfg(target_os = "windows")]
pub fn acquire_single_instance(data_dir: &Path) -> Result<AcquireOutcome, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    crate::storage::settings::ensure_private_dir(data_dir)?;
    let fp = fingerprint(data_dir);
    let mutex_name = to_wide_null(&format!("Local\\CicadaSingleInstance-{fp}"));
    let pipe_name = format!(r"\\.\pipe\cicada-ipc-{fp}");

    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, mutex_name.as_ptr()) };
    if handle.is_null() {
        return Err("创建单实例互斥锁失败".to_string());
    }
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already {
        unsafe { CloseHandle(handle) };
        for _ in 0..10 {
            if win_pipe_send(&pipe_name, b"show\n") {
                return Ok(AcquireOutcome::ForwardedToExisting);
            }
            thread::sleep(Duration::from_millis(30));
        }
        return Ok(AcquireOutcome::ForwardedToExisting);
    }

    Ok(AcquireOutcome::Primary(SingleInstanceGuard {
        mutex_handle: handle as isize,
        pipe_name,
        stop: Arc::new(AtomicBool::new(false)),
        worker: None,
    }))
}

#[cfg(not(any(unix, target_os = "windows")))]
pub fn acquire_single_instance(_data_dir: &Path) -> Result<AcquireOutcome, String> {
    Ok(AcquireOutcome::Primary(SingleInstanceGuard {}))
}

#[cfg(any(unix, target_os = "windows"))]
fn fingerprint(data_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data_dir.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(12);
    for b in digest.iter().take(6) {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[cfg(target_os = "windows")]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(target_os = "windows")]
fn win_pipe_send(pipe_name: &str, payload: &[u8]) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, OPEN_EXISTING,
    };
    let wide = to_wide_null(pipe_name);
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut written: u32 = 0;
    let ok = unsafe {
        WriteFile(
            handle,
            payload.as_ptr(),
            payload.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        ) != 0
    };
    if ok {
        unsafe {
            FlushFileBuffers(handle);
            let mut reply = [0u8; 8];
            let mut read: u32 = 0;
            let _ = ReadFile(
                handle,
                reply.as_mut_ptr(),
                reply.len() as u32,
                &mut read,
                std::ptr::null_mut(),
            );
        }
    }
    unsafe { CloseHandle(handle) };
    ok
}

#[cfg(target_os = "windows")]
fn win_pipe_server_loop<F>(pipe_name: &str, stop: &AtomicBool, on_cmd: F, waker: Waker)
where
    F: Fn(InstanceCommand) + Send + 'static,
{
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let wide = to_wide_null(pipe_name);
    while !stop.load(Ordering::Acquire) {
        let pipe = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                128,
                128,
                0,
                std::ptr::null(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let connected = unsafe {
            ConnectNamedPipe(pipe, std::ptr::null_mut()) != 0
                || GetLastError() == ERROR_PIPE_CONNECTED
        };
        if connected && !stop.load(Ordering::Acquire) {
            let mut buf = [0u8; 32];
            let mut read: u32 = 0;
            if unsafe {
                ReadFile(
                    pipe,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                ) != 0
            } && buf[..read as usize].starts_with(b"show")
            {
                let mut written: u32 = 0;
                unsafe {
                    let _ = WriteFile(
                        pipe,
                        b"ok\n".as_ptr(),
                        3,
                        &mut written,
                        std::ptr::null_mut(),
                    );
                    FlushFileBuffers(pipe);
                }
                on_cmd(InstanceCommand::ShowMainWindow);
                waker.wake();
            }
        }
        unsafe {
            DisconnectNamedPipe(pipe);
            CloseHandle(pipe);
        }
    }
}
