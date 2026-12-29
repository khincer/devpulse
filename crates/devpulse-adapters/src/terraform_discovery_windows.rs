use std::{
    ffi::OsString,
    fs::File,
    io,
    mem::offset_of,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
};

use windows_sys::Win32::{
    Foundation::ERROR_NO_MORE_FILES,
    Storage::FileSystem::{
        FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ID_BOTH_DIR_INFO, FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo,
        GetFileInformationByHandleEx,
    },
};

use super::{Entry, EntryKind};

const BUFFER_SIZE: usize = 16 * 1024;
const NAME_OFFSET: usize = offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);

// FILE_ID_BOTH_DIR_INFO records are required to be aligned on an 8-byte boundary.
#[repr(align(8))]
struct Buffer([u8; BUFFER_SIZE]);

pub(super) fn visit_entries(
    directory: &File,
    mut visit: impl FnMut(Entry) -> bool,
) -> io::Result<()> {
    let mut buffer = Box::new(Buffer([0; BUFFER_SIZE]));
    let mut class = FileIdBothDirectoryRestartInfo;
    loop {
        buffer.0.fill(0);
        // The handle is an opened directory; the aligned buffer is writable for BUFFER_SIZE bytes.
        let success = unsafe {
            GetFileInformationByHandleEx(
                directory.as_raw_handle(),
                class,
                buffer.0.as_mut_ptr().cast(),
                BUFFER_SIZE as u32,
            )
        };
        if success == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(())
            } else {
                Err(error)
            };
        }
        class = FileIdBothDirectoryInfo;

        let mut bytes = &buffer.0[..];
        loop {
            let invalid_data = || io::Error::from(io::ErrorKind::InvalidData);
            let read_u32 = |offset: usize| {
                let bytes = bytes.get(offset..offset + 4).ok_or_else(invalid_data)?;
                Ok::<_, io::Error>(u32::from_le_bytes(
                    bytes.try_into().map_err(|_| invalid_data())?,
                ))
            };
            let next = read_u32(offset_of!(FILE_ID_BOTH_DIR_INFO, NextEntryOffset))? as usize;
            let length = read_u32(offset_of!(FILE_ID_BOTH_DIR_INFO, FileNameLength))? as usize;
            let attributes = read_u32(offset_of!(FILE_ID_BOTH_DIR_INFO, FileAttributes))?;
            let end = NAME_OFFSET.checked_add(length).ok_or_else(invalid_data)?;
            if length == 0
                || !length.is_multiple_of(2)
                || (next != 0 && (next < end || !next.is_multiple_of(8)))
            {
                return Err(invalid_data());
            }
            let units: Vec<u16> = bytes
                .get(NAME_OFFSET..end)
                .ok_or_else(invalid_data)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .collect();
            if units != [b'.' as u16] && units != [b'.' as u16, b'.' as u16] {
                let name = OsString::from_wide(&units);
                let kind = entry_kind(attributes);
                if !visit(Ok((name, kind))) {
                    return Ok(());
                }
            }
            if next == 0 {
                break;
            }
            bytes = bytes.get(next..).ok_or_else(invalid_data)?;
        }
    }
}

fn entry_kind(attributes: u32) -> EntryKind {
    let link = attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    if attributes & FILE_ATTRIBUTE_DEVICE != 0
        || (link && attributes & FILE_ATTRIBUTE_DIRECTORY != 0)
    {
        EntryKind::Skip
    } else if link {
        EntryKind::Link
    } else if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
        EntryKind::Directory
    } else {
        EntryKind::File
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_file_links_are_reported_as_links() {
        let link = FILE_ATTRIBUTE_REPARSE_POINT;
        assert!(entry_kind(link) == EntryKind::Link);
        assert!(entry_kind(link | FILE_ATTRIBUTE_DIRECTORY) == EntryKind::Skip);
        assert!(entry_kind(link | FILE_ATTRIBUTE_DEVICE) == EntryKind::Skip);
        assert!(entry_kind(FILE_ATTRIBUTE_DIRECTORY) == EntryKind::Directory);
        assert!(entry_kind(0) == EntryKind::File);
    }
}
