//! Child processes run under a supervisor (this app's own binary with `--supervise`).
//! The app holds the supervisor's stdin pipe. Closing it, on purpose or because the app died,
//! kills the whole tree, so there is no way to leave yt-dlp or ffmpeg behind.
use std::ffi::OsString;
use std::io::{self, Read};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Closing this stops the process tree. Cheap to clone and safe to call twice.
#[derive(Clone, Default)]
pub struct Stopper(Arc<Mutex<Option<ChildStdin>>>);

impl Stopper {
    pub fn stop(&self) {
        self.0.lock().unwrap().take();
    }
}

/// `tmp` becomes the child's temp folder. The one-file yt-dlp build unpacks itself there and can
/// leave that behind when stopped, so it has to be somewhere the app is free to empty.
pub fn spawn(supervisor: &[OsString], program: &std::path::Path, args: &[OsString], tmp: &std::path::Path) -> io::Result<(Child, Stopper)> {
    let mut cmd = Command::new(&supervisor[0]);
    cmd.args(&supervisor[1..]).arg(program).args(args);
    cmd.env("TMPDIR", tmp).env("TEMP", tmp).env("TMP", tmp);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    no_window(&mut cmd);
    let mut child = cmd.spawn()?;
    let stopper = Stopper(Arc::new(Mutex::new(child.stdin.take())));
    Ok((child, stopper))
}

pub fn no_window(_cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        _cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
}

static SIGNALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_signal(_: libc::c_int) {
    SIGNALLED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Entry point of the supervisor process. `args` is the program followed by its arguments.
pub fn supervise(mut args: impl Iterator<Item = OsString>) -> i32 {
    let Some(program) = args.next() else { return 2 };
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::null());
    no_window(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    let _job = windows_job(); // children inherit it; it kills them when we exit
    // Ctrl+C or a closing terminal signals us along with the app, and the child's separate group
    // would not hear it. A handler, not SIG_IGN, which the child would inherit across exec.
    #[cfg(unix)]
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        unsafe { libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERROR: could not start: {e}");
            return 127;
        }
    };
    let pid = child.id();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || {
        let mut sink = [0u8; 64];
        while matches!(io::stdin().read(&mut sink), Ok(n) if n > 0) {}
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return status.code().unwrap_or(1);
        }
        if stop.load(std::sync::atomic::Ordering::SeqCst) || SIGNALLED.load(std::sync::atomic::Ordering::SeqCst) {
            kill_tree(pid, &mut child);
            return 130;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
fn kill_tree(pid: u32, child: &mut Child) {
    let group = -(pid as i32);
    // SIGTERM first so the one-file yt-dlp build can delete its unpack folder.
    unsafe { libc::kill(group, libc::SIGTERM) };
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let _ = child.try_wait(); // reap the leader so it does not count as a live member
        if unsafe { libc::kill(group, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe { libc::kill(group, libc::SIGKILL) };
    let _ = child.wait();
}

#[cfg(windows)]
fn kill_tree(_pid: u32, _child: &mut Child) {
    let _ = Instant::now(); // returning from supervise closes the job, which kills the tree
}

#[cfg(windows)]
fn windows_job() -> windows_sys::Win32::Foundation::HANDLE {
    use windows_sys::Win32::System::{JobObjects::*, Threading::GetCurrentProcess};
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as _, std::mem::size_of_val(&info) as u32);
        AssignProcessToJobObject(job, GetCurrentProcess());
        job
    }
}

/// Free bytes on the volume holding `path`, or None if it cannot be asked.
#[cfg(unix)]
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

#[cfg(windows)]
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    (ok != 0).then_some(free)
}
