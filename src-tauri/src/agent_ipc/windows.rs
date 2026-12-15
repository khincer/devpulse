use std::{
    ffi::c_void,
    fs::OpenOptions,
    io,
    mem::size_of,
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    },
    ptr::null_mut,
};

use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LocalFree},
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_WRITE_DATA, READ_CONTROL,
        SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT, SYNCHRONIZE,
    },
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

// Do not grant GENERIC_WRITE: its mapping includes FILE_CREATE_PIPE_INSTANCE.
// Windows checks FILE_READ_ATTRIBUTES when opening the client, even when the
// caller does not request that bit explicitly.
const CLIENT_ACCESS: u32 =
    FILE_READ_ATTRIBUTES | FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | SYNCHRONIZE;

#[derive(Clone)]
pub(super) struct UserSid(String);

impl UserSid {
    pub(super) fn current() -> io::Result<Self> {
        let mut raw_token = null_mut();
        // SAFETY: The pseudo-process handle is valid and raw_token is writable.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcessToken returned a new owned token handle.
        let token = unsafe { OwnedHandle::from_raw_handle(raw_token) };
        let mut size = 0;
        // SAFETY: Null buffer with size zero is the documented size query.
        let result = unsafe {
            GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size)
        };
        if result != 0
            || io::Error::last_os_error().raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32)
            || !(size_of::<TOKEN_USER>()..=65_536).contains(&(size as usize))
        {
            return Err(io::Error::other("Could not size the current user token"));
        }
        // TOKEN_USER includes a pointer; keep the buffer pointer-aligned.
        let mut buffer = vec![0_usize; (size as usize).div_ceil(size_of::<usize>())];
        // SAFETY: The aligned buffer is writable for at least size bytes.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut size,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Successful TokenUser query initialized TOKEN_USER and its SID
        // in buffer; neither outlives the conversion below.
        let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
        sid_string(user.User.Sid).map(Self)
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }

    pub(super) fn create_server(&self, name: &str) -> io::Result<NamedPipeServer> {
        // Explicitly set the owner even for tokens whose default owner is a
        // group. Only the user's SID receives an ACE; no inherited/default DACL.
        let sddl: Vec<u16> = format!("O:{sid}D:P(A;;0x{CLIENT_ACCESS:x};;;{sid})", sid = self.0)
            .encode_utf16()
            .chain([0])
            .collect();
        let mut raw_descriptor = null_mut();
        // SAFETY: sddl is a terminated UTF-16 string and the out-pointer is valid.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut raw_descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let descriptor = LocalAllocation(raw_descriptor);
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        // SAFETY: The attributes and their valid descriptor live throughout
        // creation. Neither pointer is retained by the system after the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .max_instances(1)
                .create_with_security_attributes_raw(
                    name,
                    (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
                )
        }
    }

    pub(super) fn open_client(&self, name: &str) -> io::Result<NamedPipeClient> {
        let pipe = OpenOptions::new()
            .access_mode(CLIENT_ACCESS)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OVERLAPPED)
            .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
            .open(name)?;
        let mut owner = null_mut();
        let mut raw_descriptor = null_mut();
        // SAFETY: The live pipe handle includes READ_CONTROL and all non-null
        // output pointers are writable. The owner SID borrows the descriptor.
        let status = unsafe {
            GetSecurityInfo(
                pipe.as_raw_handle(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut raw_descriptor,
            )
        };
        let _descriptor = LocalAllocation(raw_descriptor);
        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        if sid_string(owner)? != self.0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // SAFETY: This is an overlapped named-pipe client handle; its sole
        // ownership is transferred to Tokio, including on registration error.
        unsafe { NamedPipeClient::from_raw_handle(pipe.into_raw_handle()) }
    }
}

fn sid_string(sid: PSID) -> io::Result<String> {
    if sid.is_null() {
        return Err(io::Error::other("Missing SID"));
    }
    let mut wide = null_mut();
    // SAFETY: Callers supply live SID pointers from the token or pipe descriptor.
    if unsafe { ConvertSidToStringSidW(sid, &mut wide) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _allocation = LocalAllocation(wide.cast());
    // SAFETY: ConvertSidToStringSidW returned a NUL-terminated UTF-16 string.
    let length = (0..).take_while(|&i| unsafe { *wide.add(i) } != 0).count();
    let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(wide, length) })
        .map_err(io::Error::other)?;
    if sid.starts_with("S-") && sid[2..].bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        Ok(sid)
    } else {
        Err(io::Error::other("Invalid SID"))
    }
}

struct LocalAllocation(*mut c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The Win32 API transferred this LocalFree allocation to us.
            unsafe { LocalFree(self.0) };
        }
    }
}
