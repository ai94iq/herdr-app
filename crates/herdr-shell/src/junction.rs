use std::{
    fs::OpenOptions,
    io,
    os::windows::{ffi::OsStrExt as _, fs::OpenOptionsExt as _, io::AsRawHandle as _},
    path::Path,
};

use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT},
    System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT},
};

const MOUNT_POINT_TAG: u32 = 0xA000_0003;
const NAME_FIELDS_LENGTH: usize = 8;

pub(crate) fn create(target: &Path, link: &Path) -> io::Result<()> {
    let data = reparse_data(target)?;
    std::fs::create_dir(link)?;
    set_reparse_data(link, &data).inspect_err(|_| {
        let _ = std::fs::remove_dir(link);
    })
}

fn reparse_data(target: &Path) -> io::Result<Vec<u8>> {
    let absolute = std::path::absolute(target)?;
    let wide: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    let verbatim: Vec<u16> = r"\\?\".encode_utf16().collect();
    let path = wide.strip_prefix(verbatim.as_slice()).unwrap_or(&wide);
    if path.get(1) != Some(&u16::from(b':')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a junction can only point at a local drive",
        ));
    }

    let substitute: Vec<u16> = r"\??\".encode_utf16().chain(path.iter().copied()).collect();
    let substitute_length = substitute.len() * 2;
    let print_length = path.len() * 2;
    let data_length = NAME_FIELDS_LENGTH + substitute_length + print_length + 4;
    let too_long = |_| io::Error::from(io::ErrorKind::InvalidFilename);

    let mut data = MOUNT_POINT_TAG.to_le_bytes().to_vec();
    for field in [
        data_length,
        0,
        0,
        substitute_length,
        substitute_length + 2,
        print_length,
    ] {
        data.extend(u16::try_from(field).map_err(too_long)?.to_le_bytes());
    }
    for unit in substitute.iter().chain(&[0]).chain(path).chain(&[0]) {
        data.extend(unit.to_le_bytes());
    }
    Ok(data)
}

fn set_reparse_data(link: &Path, data: &[u8]) -> io::Result<()> {
    let directory = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(link)?;
    unsafe {
        DeviceIoControl(
            HANDLE(directory.as_raw_handle()),
            FSCTL_SET_REPARSE_POINT,
            Some(data.as_ptr().cast()),
            data.len() as u32,
            None,
            0,
            None,
            None,
        )
    }
    .map_err(io::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_junction_resolves_to_its_target_and_removing_it_keeps_the_target() {
        let root = tempfile::tempdir().expect("a directory");
        let target = root.path().join("target");
        let link = root.path().join("link");
        std::fs::create_dir(&target).expect("a target");
        std::fs::write(target.join("index.js"), "kept").expect("a file");

        create(&target.canonicalize().expect("a target"), &link).expect("a junction");

        assert_eq!(
            link.canonicalize().expect("the junction resolves"),
            target.canonicalize().expect("a target")
        );
        std::fs::remove_dir(&link).expect("the junction is removed");
        assert_eq!(
            std::fs::read_to_string(target.join("index.js")).expect("the target survives"),
            "kept"
        );
    }

    #[test]
    fn a_junction_to_a_network_share_is_refused_without_leaving_a_directory() {
        let root = tempfile::tempdir().expect("a directory");
        let link = root.path().join("link");

        let error = create(Path::new(r"\\server\share\target"), &link).expect_err("a refusal");

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(!link.exists());
    }
}
