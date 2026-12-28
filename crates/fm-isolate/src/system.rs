//! What differs between the systems: how a worker starts, how it ends, and what it may not do.

use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::section::Section;

pub use os::*;

/// Private memory of a worker.
const MEMORY: u64 = 2 << 30;

/// Both directions between the host and a worker.
pub struct Pipe {
    pub read: Box<dyn Read + Send>,
    pub write: Box<dyn Write + Send>,
}

/// Freed memory stays with the process for the next picture. Otherwise every picture gets its pages
/// from the system again, which takes longer than a TIFF file needs to be read. The memory goes with
/// the worker, which ends soon after its last job. Has to run before there is a second thread.
pub fn keep_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::ffi::c_int;
        unsafe extern "C" {
            fn mallopt(name: c_int, value: c_int) -> c_int;
        }
        const TRIM_THRESHOLD: c_int = -1;
        const TOP_PAD: c_int = -2;
        const MMAP_THRESHOLD: c_int = -3;
        for (name, value) in [
            (TRIM_THRESHOLD, 1 << 30),
            (TOP_PAD, 64 << 20),
            (MMAP_THRESHOLD, 32 << 20),
        ] {
            // SAFETY: it only sets a number of the allocator.
            unsafe { mallopt(name, value) };
        }
    }
}

fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    // What the libraries and a panic print helps only while the program is developed.
    command.stderr(if cfg!(debug_assertions) {
        Stdio::inherit()
    } else {
        Stdio::null()
    });
    command
}

#[cfg(windows)]
mod os {
    use std::ffi::c_void;
    use std::fs::File;
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _, FromRawHandle as _, OwnedHandle};
    use std::os::windows::process::CommandExt as _;
    use std::process::Child;
    use std::ptr;

    use windows_sys::Win32::Foundation::{DuplicateHandle, HANDLE};
    use windows_sys::Win32::Security::{
        CreateWellKnownSid, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES, SetTokenInformation,
        TOKEN_ADJUST_DEFAULT, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
        WinLowLabelSid,
    };
    use windows_sys::Win32::System::Diagnostics::Debug::{
        SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Memory::{FILE_MAP_READ, FILE_MAP_WRITE};
    use windows_sys::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, DETACHED_PROCESS, GetCurrentProcess, OpenProcessToken,
        SetPriorityClass,
    };

    use super::*;

    /// Ends the worker when the last handle closes, also when the host has crashed.
    pub struct Guard(#[allow(dead_code)] OwnedHandle);

    fn check(result: i32) -> io::Result<()> {
        if result == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// The number is the handle of the section in the worker.
    pub fn start(program: &Path, section: &Section) -> io::Result<(Child, Guard, Pipe, u64)> {
        let mut child = command(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Without a console window, and without the process that would serve one.
            .creation_flags(DETACHED_PROCESS)
            .spawn()?;
        // The worker does nothing before the first message, which comes after this.
        let guarded = guard(&child).and_then(|guard| Ok((guard, share(&child, section)?)));
        let (guard, handle) = match guarded {
            Ok(both) => both,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        let missing = || io::Error::from(io::ErrorKind::BrokenPipe);
        let pipe = Pipe {
            read: Box::new(child.stdout.take().ok_or_else(missing)?),
            write: Box::new(child.stdin.take().ok_or_else(missing)?),
        };
        Ok((child, guard, pipe, handle))
    }

    fn guard(child: &Child) -> io::Result<Guard> {
        // SAFETY: a job without a name. The handle is checked and new.
        let job = unsafe {
            let job = CreateJobObjectW(ptr::null(), ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(job)
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = MEMORY as usize;
        // SAFETY: the structure belongs to this class and has this size. Both handles are open.
        unsafe {
            check(SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            ))?;
            check(AssignProcessToJobObject(
                job.as_raw_handle(),
                child.as_raw_handle(),
            ))?;
        }
        Ok(Guard(job))
    }

    fn share(child: &Child, section: &Section) -> io::Result<u64> {
        let mut handle: HANDLE = ptr::null_mut();
        // SAFETY: all handles are open. The new one belongs to the worker.
        check(unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                section.handle.as_raw_handle(),
                child.as_raw_handle(),
                &raw mut handle,
                FILE_MAP_READ | FILE_MAP_WRITE,
                0,
                0,
            )
        })?;
        Ok(handle.addr() as u64)
    }

    /// The end of the pipe in the worker.
    pub fn inherited() -> io::Result<Pipe> {
        // SAFETY: only sets flags. A crash must end the process at once and show nothing.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
        let read = io::stdin().as_handle().try_clone_to_owned()?;
        let write = io::stdout().as_handle().try_clone_to_owned()?;
        Ok(Pipe {
            read: Box::new(File::from(read)),
            write: Box::new(File::from(write)),
        })
    }

    pub fn open_section(handle: u64) -> io::Result<Section> {
        let handle = ptr::without_provenance_mut::<c_void>(handle as usize);
        if handle.is_null() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: the host has made this handle for us and names it once.
        Section::open(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    /// Puts the process behind those that the user waits for.
    pub fn step_back() {
        // SAFETY: the pseudo handle of this process is always valid.
        unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
    }

    /// Gives up rights for good. The job of the host has the other limits.
    pub fn restrict(_: &str) -> String {
        match low_integrity() {
            Ok(()) => "job object, low integrity level".into(),
            Err(error) => format!("job object, no low integrity level: {error}"),
        }
    }

    /// The process can still read files, but change nothing that belongs to the user.
    fn low_integrity() -> io::Result<()> {
        let mut sid = [0_u32; SECURITY_MAX_SID_SIZE as usize / 4];
        let mut len = SECURITY_MAX_SID_SIZE;
        let sid = sid.as_mut_ptr().cast();
        // SAFETY: there is room for the largest SID, which outlives the calls. The handle is checked
        // and new.
        unsafe {
            check(CreateWellKnownSid(
                WinLowLabelSid,
                ptr::null_mut(),
                sid,
                &raw mut len,
            ))?;
            let mut token: HANDLE = ptr::null_mut();
            let access = TOKEN_ADJUST_DEFAULT | TOKEN_QUERY;
            check(OpenProcessToken(
                GetCurrentProcess(),
                access,
                &raw mut token,
            ))?;
            let token = OwnedHandle::from_raw_handle(token);
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES {
                    Sid: sid,
                    Attributes: SE_GROUP_INTEGRITY as u32,
                },
            };
            check(SetTokenInformation(
                token.as_raw_handle(),
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size_of_val(&label) as u32 + len,
            ))
        }
    }

    /// The job ends the worker together with the host.
    pub struct Parent;

    impl Parent {
        pub fn find() -> Self {
            Self
        }

        pub fn is_gone(&self) -> bool {
            false
        }
    }
}

#[cfg(unix)]
mod os {
    use std::fs::File;
    use std::os::fd::{AsFd as _, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::process::Child;

    use rustix::process::{Resource, Rlimit, setrlimit};

    use super::*;

    /// The end of the pipe ends the worker.
    pub struct Guard;

    /// Standard input of the worker is a socket for both directions, standard output the section.
    pub fn start(program: &Path, section: &Section) -> io::Result<(Child, Guard, Pipe, u64)> {
        let (ours, theirs) = UnixStream::pair()?;
        let child = command(program)
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::from(section.file.try_clone()?))
            // The command holds the other end of the socket until it is dropped here.
            .spawn()?;
        Ok((child, Guard, both_ways(ours)?, 0))
    }

    fn both_ways(socket: UnixStream) -> io::Result<Pipe> {
        Ok(Pipe {
            read: Box::new(socket.try_clone()?),
            write: Box::new(socket),
        })
    }

    /// The end of the pipe in the worker.
    pub fn inherited() -> io::Result<Pipe> {
        let socket = io::stdin().as_fd().try_clone_to_owned()?;
        both_ways(UnixStream::from(socket))
    }

    pub fn open_section(_: u64) -> io::Result<Section> {
        let file = io::stdout().as_fd().try_clone_to_owned()?;
        // Libraries that print must not write into the pixels.
        let nothing = File::options().read(true).write(true).open("/dev/null")?;
        rustix::stdio::dup2_stdin(&nothing)?;
        rustix::stdio::dup2_stdout(&nothing)?;
        Section::open(file)
    }

    /// Puts the process behind those that the user waits for. Has to run before it has a second
    /// thread. On macOS a lower class also means the slow cores.
    pub fn step_back() {
        #[cfg(target_os = "linux")]
        let _ = rustix::process::setpriority_process(None, 5);
    }

    fn limit(resource: Resource, most: u64) -> io::Result<()> {
        let most = Some(most);
        Ok(setrlimit(
            resource,
            Rlimit {
                current: most,
                maximum: most,
            },
        )?)
    }

    /// Gives up rights for good. Has to run before the process has a second thread. `libmpv` may be
    /// loaded from its place later.
    #[cfg(target_os = "linux")]
    pub fn restrict(libmpv: &str) -> String {
        use rustix::process::{DumpableBehavior, set_dumpable_behavior};
        use rustix::thread::set_no_new_privs;

        let mut words = Vec::new();
        let mut step = |name: &str, result: io::Result<()>| {
            words.push(match result {
                Ok(()) => name.to_owned(),
                Err(error) => format!("no {name}: {error}"),
            });
        };
        // Libraries, stacks and the shared memory take addresses too, and little memory.
        let addresses = MEMORY + (crate::section::SIZE as u64) + (1 << 30);
        step("memory limit", limit(Resource::As, addresses));
        // A limit of 0 would not count when another program takes the dumps, as on Ubuntu, and to write
        // one down holds a dead worker for seconds.
        let dumps = set_dumpable_behavior(DumpableBehavior::NotDumpable);
        step("core dumps off", dumps.map_err(Into::into));
        let privileges = set_no_new_privs(true).map_err(io::Error::from);
        step("new privileges off", privileges);
        step("Landlock", super::landlock::restrict(libmpv));
        words.join(", ")
    }

    /// Gives up rights for good. Memory is limited by [`super::Capped`].
    #[cfg(target_os = "macos")]
    pub fn restrict(_: &str) -> String {
        use std::ffi::{CStr, c_char, c_int};
        unsafe extern "C" {
            fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
        }
        const PROFILE: &CStr = c"(version 1)(allow default)(deny network*)(deny file-write*)(deny process-exec*)(deny process-fork)";
        let _ = limit(Resource::Core, 0);
        let mut error = std::ptr::null_mut();
        // SAFETY: the text ends with zero. The message about an error is left in memory.
        let result = unsafe { sandbox_init(PROFILE.as_ptr(), 0, &raw mut error) };
        if result == 0 {
            "memory limit of the allocator, sandbox without network, writing and programs".into()
        } else {
            "memory limit of the allocator, no sandbox".into()
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn restrict(_: &str) -> String {
        let _ = limit(
            Resource::As,
            MEMORY + (crate::section::SIZE as u64) + (1 << 30),
        );
        "memory limit".into()
    }

    /// A worker that is busy does not see the end of its pipe. The death signal of Linux would come
    /// too early, since it belongs to the thread that has started the worker.
    pub struct Parent(u32);

    impl Parent {
        pub fn find() -> Self {
            Self(std::os::unix::process::parent_id())
        }

        pub fn is_gone(&self) -> bool {
            std::os::unix::process::parent_id() != self.0
        }
    }
}

/// Landlock without a crate: three system calls that glibc has no functions for.
#[cfg(target_os = "linux")]
mod landlock {
    use std::ffi::{c_int, c_long};
    use std::fs::File;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::path::PathBuf;
    use std::{env, io, ptr};

    // Equal on all architectures.
    const CREATE_RULESET: c_long = 444;
    const ADD_RULE: c_long = 445;
    const RESTRICT_SELF: c_long = 446;
    const ASK_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: c_int = 1;

    const EXECUTE: u64 = 1 << 0;
    const READ_FILE: u64 = 1 << 2;
    const READ_DIR: u64 = 1 << 3;
    const ALL_TCP: u64 = 0b11;

    /// Finds a folder without the right to read it.
    const O_PATH: i32 = 0o10_000_000;

    #[repr(C)]
    struct Ruleset {
        files: u64,
        network: u64,
    }

    #[repr(C, packed)]
    struct Beneath {
        allowed: u64,
        folder: i32,
    }

    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
    }

    fn check(result: c_long) -> io::Result<c_long> {
        if result < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(result)
        }
    }

    /// From now on this thread and those it starts can open nothing for writing, and read only the
    /// folders of libraries and fonts.
    pub fn restrict(libmpv: &str) -> io::Result<()> {
        // SAFETY: with this flag the call only tells a number.
        let version = check(unsafe {
            syscall(CREATE_RULESET, ptr::null::<Ruleset>(), 0_usize, ASK_VERSION)
        })?;
        let rules = Ruleset {
            files: match version {
                1 => (1 << 13) - 1,
                2 => (1 << 14) - 1,
                _ => (1 << 15) - 1,
            },
            network: if version >= 4 { ALL_TCP } else { 0 },
        };
        // Older versions know the first field only.
        let size = if version >= 4 {
            size_of::<Ruleset>()
        } else {
            size_of::<u64>()
        };
        // SAFETY: the structure lives through the call. The descriptor is checked and new.
        let rules = unsafe {
            let file = check(syscall(CREATE_RULESET, &raw const rules, size, 0_u32))?;
            OwnedFd::from_raw_fd(file as i32)
        };
        for folder in folders(libmpv) {
            let mut options = File::options();
            let options = options.read(true).custom_flags(O_PATH);
            let Ok(file) = options.open(&folder) else {
                continue;
            };
            if !file.metadata().is_ok_and(|about| about.is_dir()) {
                continue;
            }
            let beneath = Beneath {
                allowed: EXECUTE | READ_FILE | READ_DIR,
                folder: file.as_raw_fd(),
            };
            // SAFETY: both descriptors are open, and the structure lives through the call.
            check(unsafe {
                syscall(
                    ADD_RULE,
                    rules.as_raw_fd(),
                    RULE_PATH_BENEATH,
                    &raw const beneath,
                    0_u32,
                )
            })?;
        }
        // SAFETY: the descriptor is open.
        check(unsafe { syscall(RESTRICT_SELF, rules.as_raw_fd(), 0_u32) })?;
        Ok(())
    }

    fn folders(libmpv: &str) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = ["/usr", "/lib", "/lib64", "/etc", "/nix/store"]
            .map(Into::into)
            .into();
        let program = env::current_exe().unwrap_or_default();
        folders.extend(program.parent().map(Into::into));
        folders.extend(PathBuf::from(libmpv).parent().map(Into::into));
        if let Some(paths) = env::var_os("LD_LIBRARY_PATH") {
            folders.extend(env::split_paths(&paths));
        }
        folders.extend(env::var_os("FASTMEDIA_FFMPEG").map(Into::into));
        if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
            folders.push(home.join(".fonts"));
            folders.push(home.join(".local/share/fonts"));
        }
        // An empty name would be the working folder.
        folders.retain(|folder| folder.is_absolute());
        folders
    }
}

/// An allocator that gives no more than a worker may have, since macOS limits no process. It does not
/// see what C libraries take.
#[cfg(target_os = "macos")]
pub struct Capped;

#[cfg(target_os = "macos")]
mod capped {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering};

    static USED: AtomicU64 = AtomicU64::new(0);

    fn take(bytes: usize) -> bool {
        let used = USED.fetch_add(bytes as u64, Ordering::Relaxed);
        let fits = used.saturating_add(bytes as u64) <= super::MEMORY;
        if !fits {
            give_back(bytes);
        }
        fits
    }

    fn give_back(bytes: usize) {
        USED.fetch_sub(bytes as u64, Ordering::Relaxed);
    }

    // SAFETY: everything comes from and goes to the allocator of the system, or is null.
    unsafe impl GlobalAlloc for super::Capped {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if !take(layout.size()) {
                return std::ptr::null_mut();
            }
            // SAFETY: up to the caller.
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if !take(layout.size()) {
                return std::ptr::null_mut();
            }
            // SAFETY: up to the caller.
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn dealloc(&self, place: *mut u8, layout: Layout) {
            give_back(layout.size());
            // SAFETY: up to the caller.
            unsafe { System.dealloc(place, layout) };
        }

        unsafe fn realloc(&self, place: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            if !take(size) {
                return std::ptr::null_mut();
            }
            // SAFETY: up to the caller.
            let new = unsafe { System.realloc(place, layout, size) };
            give_back(if new.is_null() { size } else { layout.size() });
            new
        }
    }
}
