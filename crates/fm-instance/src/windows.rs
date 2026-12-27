//! A named pipe. Its first instance is the lock: only one process can create it, and the system
//! removes it with the process, however that ends.

use std::io::{self, ErrorKind};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, LocalFree, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT, WaitNamedPipeW,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken,
};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::{key, remaining};

const BUFFER: u32 = 64 << 10;

#[derive(Clone, Debug)]
pub struct Address {
    /// Ends with a zero.
    pipe: Vec<u16>,
    /// The SID of this user as text.
    user: String,
}

pub fn address(data_folder: &Path) -> io::Result<Address> {
    let user = user()?;
    let mut session = 0;
    // SAFETY: `session` outlives the call.
    check(unsafe { ProcessIdToSessionId(std::process::id(), &mut session) })?;
    let folder: Vec<u8> = data_folder
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    // All users and sessions share the names of pipes.
    let name = key(&[user.as_bytes(), &session.to_le_bytes(), &folder]);
    Ok(Address {
        pipe: wide(&format!(r"\\.\pipe\FastMedia-{name}")),
        user,
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn is_code(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code as i32)
}

fn own(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the callers pass a handle that was just created and that nobody else closes.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// Memory that the system wants back through `LocalFree`.
struct Local(*mut core::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer came from a call that hands over memory of `LocalAlloc`.
        unsafe { LocalFree(self.0) };
    }
}

fn user() -> io::Result<String> {
    let mut token = null_mut();
    // SAFETY: the pseudo handle of the process is always valid, `token` outlives the call.
    check(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    let token = own(token)?;
    // A SID has at most 68 bytes. `u64` gives the alignment of `TOKEN_USER`.
    let mut buffer = [0_u64; 16];
    let mut length = 0;
    // SAFETY: the buffer has the size that is passed.
    check(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    })?;
    // SAFETY: the call has written a `TOKEN_USER`, whose SID lies in the same buffer.
    unsafe {
        let about = &*buffer.as_ptr().cast::<TOKEN_USER>();
        sid_text(about.User.Sid)
    }
}

/// # Safety
///
/// `sid` must point to a valid SID.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: the caller vouches for `sid`, `text` outlives the call.
    check(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let _memory = Local(text.cast());
    let mut length = 0;
    // SAFETY: the text ends with a zero and is read only up to it.
    let units = unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
        std::slice::from_raw_parts(text, length)
    };
    Ok(String::from_utf16_lossy(units))
}

/// Creates an instance of the pipe that only this user can open, and not from another computer.
fn instance(address: &Address, first: bool) -> io::Result<Stream> {
    let rights = wide(&format!("O:{0}D:P(A;;GA;;;{0})", address.user));
    let mut descriptor = null_mut();
    // SAFETY: the text ends with a zero, `descriptor` outlives the call.
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rights.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        )
    })?;
    let _memory = Local(descriptor);
    let security = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let first = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        0
    };
    // SAFETY: the name ends with a zero, the descriptor lives until the end of the function.
    let pipe = own(unsafe {
        CreateNamedPipeW(
            address.pipe.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | first,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &security,
        )
    })?;
    Stream::new(pipe)
}

/// Opens the other end of a free instance.
fn open(address: &Address) -> io::Result<OwnedHandle> {
    // The owner may learn who calls, but not act in the name of the caller.
    let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
    // SAFETY: the name ends with a zero, the other pointers may be null.
    own(unsafe {
        CreateFileW(
            address.pipe.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            flags,
            null_mut(),
        )
    })
}

/// Wakes a listener that waits.
pub fn poke(address: &Address) -> io::Result<()> {
    open(address).map(|_| ())
}

pub struct Listener {
    address: Address,
    /// There is always one, or another process could take the name.
    waiting: Stream,
}

impl Listener {
    /// `None` when another process is the owner.
    pub fn claim(address: &Address) -> io::Result<Option<Self>> {
        match instance(address, true) {
            Ok(waiting) => Ok(Some(Self {
                address: address.clone(),
                waiting,
            })),
            Err(error) if is_code(&error, ERROR_ACCESS_DENIED) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        let next = self
            .waiting
            .wait_for_caller()
            .and_then(|()| instance(&self.address, false));
        match next {
            Ok(next) => Ok(std::mem::replace(&mut self.waiting, next)),
            Err(error) => {
                // SAFETY: the handle is open. Makes it ready for the next caller.
                unsafe { DisconnectNamedPipe(self.waiting.raw()) };
                Err(error)
            }
        }
    }
}

/// One end of a connection.
pub struct Stream {
    pipe: OwnedHandle,
    /// Tells the end of the one operation that runs at a time.
    event: OwnedHandle,
}

impl Stream {
    fn new(pipe: OwnedHandle) -> io::Result<Self> {
        // SAFETY: null stands for the defaults and for no name.
        let event = own(unsafe { CreateEventW(null(), 1, 0, null()) })?;
        Ok(Self { pipe, event })
    }

    pub fn connect(address: &Address, deadline: Instant) -> io::Result<Self> {
        let pipe = loop {
            match open(address) {
                Err(error) if is_code(&error, ERROR_PIPE_BUSY) => {
                    let wait = millis(deadline)?;
                    // SAFETY: the name ends with a zero. The next turn finds out what happened.
                    unsafe { WaitNamedPipeW(address.pipe.as_ptr(), wait) };
                }
                opened => break opened?,
            }
        };
        let stream = Self::new(pipe)?;
        // Another user can take the name first, to learn what is opened here.
        if stream.server()? != address.user {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let mut process = 0;
        // SAFETY: the handle is open, `process` outlives the call.
        if unsafe { GetNamedPipeServerProcessId(stream.raw(), &mut process) } != 0 {
            // Only the process that the user has just started may give the focus away.
            // SAFETY: takes a number only.
            unsafe { AllowSetForegroundWindow(process) };
        }
        Ok(stream)
    }

    /// The user who created the pipe.
    fn server(&self) -> io::Result<String> {
        let mut owner = null_mut();
        let mut descriptor = null_mut();
        // SAFETY: the handle is open and may be asked for its owner, the pointers outlive the call.
        let error = unsafe {
            GetSecurityInfo(
                self.raw(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let _memory = Local(descriptor);
        // SAFETY: `owner` points into the descriptor, which is freed at the end.
        unsafe { sid_text(owner) }
    }

    fn raw(&self) -> HANDLE {
        self.pipe.as_raw_handle()
    }

    fn wait_for_caller(&self) -> io::Result<()> {
        let done = self.transfer(None, |overlapped| {
            // SAFETY: `transfer` keeps `overlapped` until the operation is over.
            unsafe { ConnectNamedPipe(self.raw(), overlapped) }
        });
        match done {
            // Somebody was faster than this call, and may even be gone again.
            Err(e) if is_code(&e, ERROR_PIPE_CONNECTED) || is_code(&e, ERROR_NO_DATA) => Ok(()),
            done => done.map(|_| ()),
        }
    }

    /// Returns 0 when the other side is gone.
    pub fn read(&self, into: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let length = u32::try_from(into.len()).unwrap_or(u32::MAX);
        let done = self.transfer(Some(deadline), |overlapped| {
            let into = into.as_mut_ptr();
            // SAFETY: the buffer is borrowed for longer than `transfer` runs, which returns only
            // when the operation is over.
            unsafe { ReadFile(self.raw(), into, length, null_mut(), overlapped) }
        });
        match done {
            Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(0),
            done => done,
        }
    }

    pub fn write(&self, bytes: &[u8], deadline: Instant) -> io::Result<usize> {
        let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        self.transfer(Some(deadline), |overlapped| {
            // SAFETY: as in `read`.
            unsafe { WriteFile(self.raw(), bytes.as_ptr(), length, null_mut(), overlapped) }
        })
    }

    /// Runs one operation to its end, or cancels it at the deadline. Returns the bytes moved.
    fn transfer(
        &self,
        deadline: Option<Instant>,
        start: impl FnOnce(*mut OVERLAPPED) -> i32,
    ) -> io::Result<usize> {
        let wait = deadline.map_or(Ok(INFINITE), millis)?;
        let mut overlapped = OVERLAPPED {
            hEvent: self.event.as_raw_handle(),
            ..OVERLAPPED::default()
        };
        let overlapped = &raw mut overlapped;
        if start(overlapped) == 0 {
            let error = io::Error::last_os_error();
            if !is_code(&error, ERROR_IO_PENDING) {
                return Err(broken(error));
            }
        }
        let mut count = 0;
        // SAFETY: the operation was started with this handle and structure.
        if unsafe { GetOverlappedResultEx(self.raw(), overlapped, &mut count, wait, 0) } != 0 {
            return Ok(count as usize);
        }
        let error = io::Error::last_os_error();
        // The system uses the structure and the buffer until the operation is really over.
        // SAFETY: as above.
        let done = unsafe {
            CancelIoEx(self.raw(), overlapped);
            GetOverlappedResult(self.raw(), overlapped, &mut count, 1)
        };
        if done != 0 {
            return Ok(count as usize);
        }
        if is_code(&error, WAIT_TIMEOUT) || is_code(&error, ERROR_IO_INCOMPLETE) {
            return Err(ErrorKind::TimedOut.into());
        }
        Err(broken(error))
    }
}

fn broken(error: io::Error) -> io::Error {
    if is_code(&error, ERROR_PIPE_NOT_CONNECTED) {
        return ErrorKind::BrokenPipe.into();
    }
    error
}

/// At least 1, because 0 has a meaning of its own for some calls.
fn millis(deadline: Instant) -> io::Result<u32> {
    let left = remaining(deadline)?.as_millis();
    Ok(u32::try_from(left).unwrap_or(INFINITE - 1).max(1))
}
