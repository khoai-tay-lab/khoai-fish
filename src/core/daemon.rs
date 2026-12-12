use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub fn state_dir() -> io::Result<PathBuf> {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("HOME")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
    #[cfg(target_os = "windows")]
    let path = PathBuf::from(base).join("khoai-fish");
    #[cfg(not(target_os = "windows"))]
    let path = PathBuf::from(base).join(".local/state/khoai-fish");
    Ok(path)
}

pub fn state_path() -> io::Result<PathBuf> {
    Ok(state_dir()?.join("state.json"))
}

pub fn pid_path() -> io::Result<PathBuf> {
    Ok(state_dir()?.join("daemon.pid"))
}

fn process_matches(pid: u32, expected: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        let mut deleted = expected.as_os_str().to_os_string();
        deleted.push(" (deleted)");
        fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .is_some_and(|actual| actual == expected || actual == PathBuf::from(deleted))
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{
                GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut exit_code = 0;
            let mut name = vec![0u16; 32768];
            let mut len = name.len() as u32;
            let alive = GetExitCodeProcess(handle, &mut exit_code) != 0 && exit_code == 259;
            let named = QueryFullProcessImageNameW(handle, 0, name.as_mut_ptr(), &mut len) != 0;
            CloseHandle(handle);
            alive
                && named
                && fs::canonicalize(PathBuf::from(String::from_utf16_lossy(
                    &name[..len as usize],
                )))
                .is_ok_and(|actual| {
                    actual
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&expected.to_string_lossy())
                })
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (pid, expected);
        false
    }
}

fn read_record(path: &Path) -> Option<(u32, PathBuf)> {
    let contents = fs::read_to_string(path).ok()?;
    let mut lines = contents.lines();
    let pid = lines.next()?.parse().ok()?;
    let executable = PathBuf::from(lines.next()?);
    Some((pid, executable))
}

pub fn running_pid() -> io::Result<Option<u32>> {
    let path = pid_path()?;
    Ok(running_pid_at(&path))
}

fn running_pid_at(path: &Path) -> Option<u32> {
    read_record(path)
        .filter(|(pid, executable)| process_matches(*pid, executable))
        .map(|(pid, _)| pid)
}

pub struct PidGuard {
    path: PathBuf,
    pid: u32,
}

impl PidGuard {
    pub fn acquire() -> io::Result<Self> {
        let path = pid_path()?;
        Self::acquire_at(path)
    }

    fn acquire_at(path: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(path.parent().unwrap())?;
        let pid = std::process::id();
        let executable = std::env::current_exe()?.canonicalize()?;
        let record = format!("{pid}\n{}\n", executable.display());
        for _ in 0..3 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    if let Err(error) = file
                        .write_all(record.as_bytes())
                        .and_then(|_| file.sync_all())
                    {
                        let _ = fs::remove_file(&path);
                        return Err(error);
                    }
                    return Ok(Self { path, pid });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    if running_pid_at(&path).is_some() {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "aquarium daemon is already running",
                        ));
                    }
                    if read_record(&path).is_none() {
                        thread::sleep(Duration::from_millis(100));
                        if running_pid_at(&path).is_some() {
                            return Err(io::Error::new(
                                io::ErrorKind::AlreadyExists,
                                "aquarium daemon is already running",
                            ));
                        }
                    }
                    fs::remove_file(&path)?;
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "PID file is busy",
        ))
    }
}

impl Drop for PidGuard {
    fn drop(&mut self) {
        if read_record(&self.path).is_some_and(|(pid, _)| pid == self.pid) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn stop() -> io::Result<()> {
    let Some(pid) = running_pid()? else {
        return Ok(());
    };
    #[cfg(target_os = "linux")]
    {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        if unsafe { kill(pid as i32, 15) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
        };
        let class: Vec<u16> = crate::platform::windows::OVERLAY_CLASS
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let ready = Instant::now() + Duration::from_secs(3);
        loop {
            unsafe {
                let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
                if !hwnd.is_null() {
                    let mut owner = 0;
                    GetWindowThreadProcessId(hwnd, &mut owner);
                    if owner == pid {
                        if PostMessageW(hwnd, WM_CLOSE, 0, 0) == 0 {
                            return Err(io::Error::last_os_error());
                        }
                        break;
                    }
                }
            }
            if running_pid()?.is_none() {
                return Ok(());
            }
            if Instant::now() >= ready {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "aquarium window is not ready",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    while running_pid()?.is_some() {
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "aquarium daemon did not stop",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn start() -> io::Result<()> {
    if running_pid()?.is_some() {
        return Ok(());
    }
    let binary = std::env::current_exe()?.canonicalize()?;
    let mut command = Command::new(binary);
    command
        .arg("--daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        unsafe extern "C" {
            fn setsid() -> i32;
        }
        unsafe {
            command.pre_exec(|| {
                if setsid() < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn()?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if running_pid()? == Some(child.id()) {
            thread::sleep(Duration::from_millis(150));
            if child.try_wait()?.is_none() && running_pid()? == Some(child.id()) {
                thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
        }
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!(
                "aquarium daemon exited with {status}"
            )));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "aquarium daemon did not start",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_prevents_duplicates_and_replaces_stale_record() {
        let directory = std::env::temp_dir().join(format!(
            "khoai-fish-daemon-test-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        let path = directory.join("daemon.pid");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&path, "0\n/missing/daemon\n").unwrap();
        let guard = PidGuard::acquire_at(path.clone()).unwrap();
        assert_eq!(running_pid_at(&path), Some(std::process::id()));
        assert_eq!(
            PidGuard::acquire_at(path.clone()).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        drop(guard);
        assert!(!path.exists());
        fs::remove_dir(directory).unwrap();
    }
}
