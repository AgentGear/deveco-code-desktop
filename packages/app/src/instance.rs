use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Debug, PartialEq, Eq)]
pub enum InstanceLockError {
    AlreadyRunning(PathBuf),
    Io(String),
}

pub struct InstanceLock {
    file: File,
}

pub fn default_instance_lock_path() -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("DEVECO_RUNE_INSTANCE_LOCK") {
        if path.is_empty() {
            return Err("DEVECO_RUNE_INSTANCE_LOCK 不能为空".to_owned());
        }
        return Ok(PathBuf::from(path));
    }
    Ok(deveco_core::user_session_path()?.with_file_name("instance.lock"))
}

pub fn acquire_waiting(wait: Duration) -> Result<InstanceLock, InstanceLockError> {
    let path = default_instance_lock_path().map_err(InstanceLockError::Io)?;
    acquire_at_with_wait(&path, wait)
}

fn exe_became_newer_after_process_started(exe_age: Duration, process_elapsed: Duration) -> bool {
    exe_age.saturating_add(Duration::from_secs(2)) < process_elapsed
}

#[cfg_attr(windows, allow(dead_code))]
fn parse_elapsed_seconds(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (days, clock) = match text.split_once('-') {
        Some((days, clock)) => (days.parse::<u64>().ok()?, clock),
        None => (0, text),
    };
    let parts = clock
        .split(':')
        .map(|part| part.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let seconds = match parts.as_slice() {
        [hours, minutes, seconds] => hours * 3600 + minutes * 60 + seconds,
        [minutes, seconds] => minutes * 60 + seconds,
        _ => return None,
    };
    Some(days * 86400 + seconds)
}

fn process_elapsed_seconds(pid: u32) -> Option<u64> {
    #[cfg(windows)]
    {
        let _ = pid;
        None
    }
    #[cfg(not(windows))]
    {
        let output = std::process::Command::new("ps")
            .args(["-o", "etime=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        parse_elapsed_seconds(&String::from_utf8_lossy(&output.stdout))
    }
}

fn process_executable(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let written = unsafe {
            libc::proc_pidpath(
                pid as libc::c_int,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
            )
        };
        if written <= 0 {
            return None;
        }
        let path = String::from_utf8_lossy(&buffer[..written as usize])
            .trim_end_matches('\0')
            .to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let output = std::process::Command::new("ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
    #[cfg(windows)]
    {
        let _ = pid;
        None
    }
}

fn same_executable(first: &Path, second: &Path) -> bool {
    match (fs::canonicalize(first), fs::canonicalize(second)) {
        (Ok(first), Ok(second)) => first == second,
        _ => first == second,
    }
}

fn lock_holder_pid(lock_path: &Path) -> Option<u32> {
    fs::read_to_string(lock_path)
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
}

pub fn stale_instance_pid(lock_path: &Path) -> Option<u32> {
    let pid = lock_holder_pid(lock_path)?;
    let process_elapsed = process_elapsed_seconds(pid)?;
    let exe = env::current_exe().ok()?;
    let modified = fs::metadata(&exe)
        .and_then(|metadata| metadata.modified())
        .ok()?;
    let exe_age = SystemTime::now().duration_since(modified).ok()?;
    if !exe_became_newer_after_process_started(exe_age, Duration::from_secs(process_elapsed)) {
        return None;
    }
    let running_exe = process_executable(pid)?;
    same_executable(&running_exe, &exe).then_some(pid)
}

pub fn running_instance_is_stale(lock_path: &Path) -> bool {
    stale_instance_pid(lock_path).is_some()
}

fn request_instance_quit(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSRunningApplication;

        NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32)
            .is_some_and(|application| application.terminate())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        unsafe { libc::kill(pid as i32, libc::SIGTERM) == 0 }
    }
    #[cfg(windows)]
    {
        windows::terminate_process(pid)
    }
}

pub enum StaleInstanceTakeover {
    Acquired(InstanceLock),
    StillRunning,
    NotStale,
}

pub fn take_over_stale_instance(lock_path: &Path, wait: Duration) -> StaleInstanceTakeover {
    let Some(pid) = stale_instance_pid(lock_path) else {
        return StaleInstanceTakeover::NotStale;
    };
    if !request_instance_quit(pid) {
        return StaleInstanceTakeover::StillRunning;
    }
    match acquire_at_with_wait(lock_path, wait) {
        Ok(lock) => StaleInstanceTakeover::Acquired(lock),
        Err(_) => StaleInstanceTakeover::StillRunning,
    }
}

#[cfg(target_os = "macos")]
pub fn notify_stale_instance() {
    let script = r#"display alert "DevEco Code Desktop 正在运行旧构建" message "磁盘上的应用已经更新为新构建，但单实例锁仍在复用旧窗口。\n\n请先在旧窗口按 ⌘Q 完全退出，再重新打开 DevEco Code Desktop。" as informational"#;
    let _ = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .status();
}

#[cfg(not(target_os = "macos"))]
pub fn notify_stale_instance() {}

fn acquire_at_with_wait(path: &Path, wait: Duration) -> Result<InstanceLock, InstanceLockError> {
    let deadline = Instant::now() + wait;
    loop {
        match acquire_at(path) {
            Err(InstanceLockError::AlreadyRunning(locked)) => {
                if Instant::now() >= deadline {
                    return Err(InstanceLockError::AlreadyRunning(locked));
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            other => return other,
        }
    }
}

pub fn acquire_at(path: &Path) -> Result<InstanceLock, InstanceLockError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            InstanceLockError::Io(format!("无法创建实例锁目录 {}: {error}", parent.display()))
        })?;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| {
            InstanceLockError::Io(format!("无法打开实例锁 {}: {error}", path.display()))
        })?;
    #[cfg(unix)]
    {
        use std::io::ErrorKind;
        use std::os::unix::io::AsRawFd;

        let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if locked != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == ErrorKind::WouldBlock {
                return Err(InstanceLockError::AlreadyRunning(path.to_path_buf()));
            }
            return Err(InstanceLockError::Io(format!(
                "无法锁定实例文件 {}: {error}",
                path.display()
            )));
        }
    }
    #[cfg(windows)]
    {
        match windows::try_lock_exclusive(&file) {
            Ok(true) => {}
            Ok(false) => return Err(InstanceLockError::AlreadyRunning(path.to_path_buf())),
            Err(error) => {
                return Err(InstanceLockError::Io(format!(
                    "无法锁定实例文件 {}: {error}",
                    path.display()
                )));
            }
        }
    }
    let _ = file.set_len(0);
    let _ = writeln!(file, "{}", std::process::id());
    let _ = file.flush();
    Ok(InstanceLock { file })
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            unsafe {
                libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
            }
        }
        #[cfg(windows)]
        {
            windows::unlock(&self.file);
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::fs::File;
    use std::io;
    use std::os::windows::io::{AsRawHandle, RawHandle};

    const ERROR_LOCK_VIOLATION: i32 = 33;
    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    const PROCESS_TERMINATE: u32 = 0x0001;
    // Lock one byte far past EOF so the PID text at offset 0 stays readable
    // by another process inspecting the lock file.
    const LOCK_OFFSET_HIGH: u32 = 0x4000_0000;
    const LOCK_LENGTH: u32 = 1;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LockFileEx(
            file: RawHandle,
            flags: u32,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn UnlockFileEx(
            file: RawHandle,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> RawHandle;
        fn TerminateProcess(process: RawHandle, exit_code: u32) -> i32;
        fn CloseHandle(object: RawHandle) -> i32;
    }

    fn lock_overlapped() -> Overlapped {
        Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            offset_high: LOCK_OFFSET_HIGH,
            event: std::ptr::null_mut(),
        }
    }

    pub(super) fn try_lock_exclusive(file: &File) -> io::Result<bool> {
        let mut overlapped = lock_overlapped();
        let locked = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                LOCK_LENGTH,
                0,
                &mut overlapped,
            )
        };
        if locked != 0 {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION) {
            Ok(false)
        } else {
            Err(error)
        }
    }

    pub(super) fn unlock(file: &File) {
        let mut overlapped = lock_overlapped();
        unsafe {
            UnlockFileEx(file.as_raw_handle(), 0, LOCK_LENGTH, 0, &mut overlapped);
        }
    }

    pub(super) fn terminate_process(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if handle.is_null() {
                return false;
            }
            let terminated = TerminateProcess(handle, 1) != 0;
            CloseHandle(handle);
            terminated
        }
    }
}

const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const UPDATE_CONFIRM_DELAY: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BuildStamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl BuildStamp {
    fn of(path: &Path) -> Option<Self> {
        let metadata = fs::metadata(path).ok()?;
        Some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateWatchPoll {
    Wait(Duration),
    Ready,
}

pub struct UpdateWatch {
    exe: PathBuf,
    stamp: BuildStamp,
    last_check: Option<Instant>,
    mismatch_since: Option<Instant>,
    ready: bool,
}

impl UpdateWatch {
    pub fn start() -> Option<Self> {
        let exe = env::current_exe().ok()?;
        Self::watching(exe)
    }

    fn watching(exe: PathBuf) -> Option<Self> {
        let stamp = BuildStamp::of(&exe)?;
        Some(Self {
            exe,
            stamp,
            last_check: None,
            mismatch_since: None,
            ready: false,
        })
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn poll(&mut self, now: Instant) -> UpdateWatchPoll {
        if self.ready {
            return UpdateWatchPoll::Ready;
        }
        if let Some(last) = self.last_check {
            let due = last + UPDATE_CHECK_INTERVAL;
            if now < due {
                return UpdateWatchPoll::Wait(due.saturating_duration_since(now));
            }
        }
        self.last_check = Some(now);
        let Some(current) = BuildStamp::of(&self.exe) else {
            self.mismatch_since = None;
            return UpdateWatchPoll::Wait(UPDATE_CHECK_INTERVAL);
        };
        if current == self.stamp {
            self.mismatch_since = None;
            return UpdateWatchPoll::Wait(UPDATE_CHECK_INTERVAL);
        }
        match self.mismatch_since {
            Some(since) if now.saturating_duration_since(since) >= UPDATE_CONFIRM_DELAY => {
                self.ready = true;
                UpdateWatchPoll::Ready
            }
            Some(_) => UpdateWatchPoll::Wait(UPDATE_CONFIRM_DELAY),
            None => {
                self.mismatch_since = Some(now);
                UpdateWatchPoll::Wait(UPDATE_CONFIRM_DELAY)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_lock_path(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        env::temp_dir().join(format!(
            "deveco-rune-{label}-{}-{nonce}.lock",
            std::process::id()
        ))
    }

    #[cfg(unix)]
    #[test]
    fn second_process_lock_is_reported_as_already_running() {
        let path = temporary_lock_path("instance");
        let first = acquire_at(&path).expect("first lock");
        assert!(matches!(
            acquire_at(&path),
            Err(InstanceLockError::AlreadyRunning(ref locked)) if locked == &path
        ));
        drop(first);
        assert!(acquire_at(&path).is_ok());
        let _ = fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn waiting_acquire_succeeds_once_the_holder_releases() {
        let path = temporary_lock_path("wait");
        let first = acquire_at(&path).expect("first lock");
        let waiter_path = path.clone();
        let waiter = std::thread::spawn(move || {
            acquire_at_with_wait(&waiter_path, Duration::from_secs(2))
                .map(|_| ())
                .map_err(|error| matches!(error, InstanceLockError::AlreadyRunning(_)))
        });
        std::thread::sleep(Duration::from_millis(160));
        drop(first);
        let outcome = waiter.join().expect("waiter thread");
        assert_eq!(outcome, Ok(()));
        let _ = fs::remove_file(&path);
    }

    #[cfg(windows)]
    #[test]
    fn windows_instance_lock_writes_a_readable_holder_pid() {
        let path = temporary_lock_path("windows-instance");
        let lock = acquire_at(&path).expect("first lock");
        assert_eq!(lock_holder_pid(&path), Some(std::process::id()));
        drop(lock);
        assert_eq!(lock_holder_pid(&path), Some(std::process::id()));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn stale_instance_detection_requires_the_binary_to_be_newer_than_the_process() {
        assert!(exe_became_newer_after_process_started(
            Duration::from_secs(5),
            Duration::from_secs(6 * 3600)
        ));
        assert!(!exe_became_newer_after_process_started(
            Duration::from_secs(3600),
            Duration::from_secs(600)
        ));
        assert!(!exe_became_newer_after_process_started(
            Duration::from_secs(600),
            Duration::from_secs(600)
        ));
        assert_eq!(
            parse_elapsed_seconds("06:31:45"),
            Some(6 * 3600 + 31 * 60 + 45)
        );
        assert_eq!(parse_elapsed_seconds("00:00"), Some(0));
        assert_eq!(
            parse_elapsed_seconds("02-13:54:01"),
            Some(2 * 86400 + 13 * 3600 + 54 * 60 + 1)
        );
        assert_eq!(parse_elapsed_seconds(""), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn current_process_reports_its_own_executable() {
        let exe = env::current_exe().expect("current exe");
        let reported = process_executable(std::process::id()).expect("ps comm");
        assert!(same_executable(&reported, &exe));
    }

    #[test]
    fn lock_holder_pid_reads_the_pid_written_by_the_lock() {
        let path = temporary_lock_path("holder");
        fs::write(&path, format!("  {}\n", std::process::id())).expect("write lock");
        assert_eq!(lock_holder_pid(&path), Some(std::process::id()));
        fs::write(&path, "").expect("clear lock");
        assert_eq!(lock_holder_pid(&path), None);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn current_lock_holder_is_not_treated_as_a_stale_instance() {
        let path = temporary_lock_path("not-stale");
        fs::write(&path, format!("{}\n", std::process::id())).expect("write lock");
        assert_eq!(stale_instance_pid(&path), None);
        assert!(!running_instance_is_stale(&path));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn update_watch_reports_a_rebuilt_binary_only_after_confirmation() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let path = env::temp_dir().join(format!(
            "deveco-rune-update-watch-{}-{nonce}.bin",
            std::process::id()
        ));
        fs::write(&path, b"build-one").expect("write binary");
        let mut watch = UpdateWatch::watching(path.clone()).expect("watch");
        let start = Instant::now();
        assert_eq!(
            watch.poll(start),
            UpdateWatchPoll::Wait(UPDATE_CHECK_INTERVAL)
        );
        assert!(!watch.is_ready());
        assert_eq!(
            watch.poll(start + UPDATE_CHECK_INTERVAL),
            UpdateWatchPoll::Wait(UPDATE_CHECK_INTERVAL)
        );
        fs::write(&path, b"build-two-longer").expect("rewrite binary");
        let detected = start + UPDATE_CHECK_INTERVAL * 2;
        assert_eq!(
            watch.poll(detected),
            UpdateWatchPoll::Wait(UPDATE_CONFIRM_DELAY)
        );
        assert!(!watch.is_ready());
        assert_eq!(
            watch.poll(detected + UPDATE_CONFIRM_DELAY),
            UpdateWatchPoll::Wait(UPDATE_CHECK_INTERVAL - UPDATE_CONFIRM_DELAY)
        );
        assert_eq!(
            watch.poll(detected + UPDATE_CHECK_INTERVAL),
            UpdateWatchPoll::Ready
        );
        assert!(watch.is_ready());
        assert_eq!(
            watch.poll(detected + UPDATE_CHECK_INTERVAL * 3),
            UpdateWatchPoll::Ready
        );
        let _ = fs::remove_file(&path);
    }
}
