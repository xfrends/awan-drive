//! An SFTP server over the files of this computer, with the rights of the user running the app.

use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode, Version};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;

/// The most one read returns, whatever is asked for.
const MAX_READ: u32 = 256 * 1024;

enum Open {
    File(std::fs::File),
    Dir(Option<Vec<File>>),
}

/// The files one connection sees.
pub struct Files {
    /// Paths are inside this folder; `None` is the whole computer.
    root: Option<PathBuf>,
    open: HashMap<String, Open>,
    next: u32,
}

impl Files {
    /// Everything on this computer that its user can open.
    pub fn everything() -> Self {
        Self { root: None, open: HashMap::new(), next: 0 }
    }

    /// Only a folder, which is `/`.
    pub fn inside(root: PathBuf) -> Self {
        Self { root: Some(root), open: HashMap::new(), next: 0 }
    }

    fn local(&self, path: &str) -> PathBuf {
        if let Some(root) = &self.root {
            return root.join(path.trim_start_matches('/'));
        }
        if path.is_empty() || path == "." {
            return std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(Into::into).unwrap_or_else(|| "/".into());
        }
        if cfg!(windows) {
            // `/C:/Users` is `C:/Users`, and a bare `C:` would be the current folder of the drive.
            let path = path.trim_start_matches('/');
            return if path.ends_with(':') { format!("{path}/").into() } else { path.into() };
        }
        path.into()
    }

    /// Whether this is the folder above the drives, which Windows does not have.
    fn above_drives(&self, path: &str) -> bool {
        cfg!(windows) && self.root.is_none() && path.starts_with('/') && path.trim_matches('/').is_empty()
    }

    fn handle(&mut self, id: u32, open: Open) -> Handle {
        self.next += 1;
        let handle = format!("h{}", self.next);
        self.open.insert(handle.clone(), open);
        Handle { id, handle: handle.into() }
    }
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "en-US".into() }
}

fn code(err: std::io::Error) -> StatusCode {
    match err.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
        std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
        _ => StatusCode::Failure,
    }
}

impl russh_sftp::server::Handler for Files {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn open(&mut self, id: u32, filename: String, flags: OpenFlags, _: FileAttributes) -> Result<Handle, Self::Error> {
        let file = std::fs::OpenOptions::new()
            .read(flags.contains(OpenFlags::READ))
            .write(flags.contains(OpenFlags::WRITE))
            .create(flags.contains(OpenFlags::CREATE))
            .create_new(flags.contains(OpenFlags::CREATE) && flags.contains(OpenFlags::EXCLUDE))
            .truncate(flags.contains(OpenFlags::TRUNCATE))
            .open(self.local(&filename))
            .map_err(code)?;
        Ok(self.handle(id, Open::File(file)))
    }

    async fn close(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Status, Self::Error> {
        self.open.remove(&String::from_utf8_lossy(handle.as_ref()).into_owned());
        Ok(ok(id))
    }

    async fn read(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, len: u32) -> Result<Data, Self::Error> {
        let Some(Open::File(file)) = self.open.get_mut(&String::from_utf8_lossy(handle.as_ref()).into_owned()) else {
            return Err(StatusCode::Failure);
        };
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        let mut data = vec![0; len.min(MAX_READ) as usize];
        let read = file.read(&mut data).map_err(code)?;
        if read == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(read);
        Ok(Data { id, data })
    }

    async fn write(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, Self::Error> {
        let Some(Open::File(file)) = self.open.get_mut(&String::from_utf8_lossy(handle.as_ref()).into_owned()) else {
            return Err(StatusCode::Failure);
        };
        file.seek(SeekFrom::Start(offset)).map_err(code)?;
        file.write_all(&data).map_err(code)?;
        Ok(ok(id))
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        let mut files = Vec::new();
        if self.above_drives(&path) {
            let drives = ('A'..='Z').map(|letter| format!("{letter}:")).filter(|drive| std::path::Path::new(&format!("{drive}/")).is_dir());
            files = drives.map(|drive| File::new(drive, FileAttributes { permissions: Some(0o040_755), ..FileAttributes::default() })).collect();
            return Ok(self.handle(id, Open::Dir(Some(files))));
        }
        for entry in std::fs::read_dir(self.local(&path)).map_err(code)? {
            // One that is deleted meanwhile does not spoil the list.
            let Ok(entry) = entry else { continue };
            let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else { continue };
            files.push(File::new(entry.file_name().to_string_lossy().into_owned(), FileAttributes::from(&metadata)));
        }
        Ok(self.handle(id, Open::Dir(Some(files))))
    }

    async fn readdir(&mut self, id: u32, handle: russh_sftp::protocol::SftpHandle) -> Result<Name, Self::Error> {
        match self.open.get_mut(&String::from_utf8_lossy(handle.as_ref()).into_owned()) {
            Some(Open::Dir(files)) => match files.take() {
                Some(files) => Ok(Name { id, files }),
                None => Err(StatusCode::Eof),
            },
            _ => Err(StatusCode::Failure),
        }
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        if self.above_drives(&path) {
            return Ok(Name { id, files: vec![File::dummy("/")] });
        }
        let local = std::fs::canonicalize(self.local(&path)).map_err(code)?;
        let path = match &self.root {
            Some(root) => {
                let root = std::fs::canonicalize(root).map_err(code)?;
                format!("/{}", local.strip_prefix(&root).map_err(|_| StatusCode::PermissionDenied)?.display())
            }
            // Windows: `\\?\C:\Users`.
            None if cfg!(windows) => format!("/{}", local.display().to_string().trim_start_matches(r"\\?\").replace('\\', "/")),
            None => local.display().to_string(),
        };
        Ok(Name { id, files: vec![File::dummy(path)] })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let metadata = std::fs::metadata(self.local(&path)).map_err(code)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&metadata) })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let metadata = std::fs::symlink_metadata(self.local(&path)).map_err(code)?;
        Ok(Attrs { id, attrs: FileAttributes::from(&metadata) })
    }

    async fn setstat(&mut self, id: u32, path: String, attrs: FileAttributes) -> Result<Status, Self::Error> {
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(self.local(&path), std::fs::Permissions::from_mode(mode)).map_err(code)?;
        }
        let _ = (&path, &attrs);
        Ok(ok(id))
    }

    async fn mkdir(&mut self, id: u32, path: String, _: FileAttributes) -> Result<Status, Self::Error> {
        std::fs::create_dir(self.local(&path)).map_err(code)?;
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
        std::fs::remove_dir(self.local(&path)).map_err(code)?;
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
        std::fs::remove_file(self.local(&path)).map_err(code)?;
        Ok(ok(id))
    }

    async fn rename(&mut self, id: u32, from: String, to: String) -> Result<Status, Self::Error> {
        std::fs::rename(self.local(&from), self.local(&to)).map_err(code)?;
        Ok(ok(id))
    }
}
