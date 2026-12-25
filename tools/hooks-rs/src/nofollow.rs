//! Calls on one name inside an open directory, none of which follows a link there, for the
//! gate lock: its paths are under `.git`, which a worker writes while the lead runs.

// openat, mkdirat and unlinkat have no safe std form.
#![allow(unsafe_code)]
use crate::plugin_export::shown;
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq)]
pub enum Kind {
    Link,
    File,
    Folder,
    Other,
}

pub struct Dir {
    file: File,
    path: String,
}

/// What a plain file held, and when it was last modified, in seconds.
pub struct Plain {
    pub text: String,
    pub mtime: i64,
}

fn seconds(file: &File) -> io::Result<i64> {
    let since = file.metadata()?.modified()?.duration_since(UNIX_EPOCH);
    Ok(since.map_or(0, |d| d.as_secs() as i64))
}

/// `openat` without following a link at `name`. Safe in a signal handler: it allocates nothing.
/// A FIFO opens at once instead of waiting for its other end.
pub fn open_at(dir: RawFd, name: &CStr, flags: libc::c_int) -> RawFd {
    let flags = flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    unsafe { libc::openat(dir, name.as_ptr(), flags, 0o666 as libc::c_uint) }
}

fn check(status: libc::c_int) -> io::Result<()> {
    match status {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn c(name: &str) -> CString {
    CString::new(name).unwrap_or_default()
}

impl Dir {
    /// The directory the others are named in, which no worker can replace: links in `path` are
    /// followed.
    pub fn root(path: &str) -> io::Result<Dir> {
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY)
            .open(path)?;
        Ok(Dir {
            file,
            path: path.to_owned(),
        })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.path)
    }

    pub fn mtime(&self) -> Option<i64> {
        seconds(&self.file).ok()
    }

    /// The names in the open directory, none when it cannot be listed.
    pub fn names(&self) -> Vec<String> {
        let mut names = Vec::new();
        // A descriptor of its own: the listing starts at the top, and closing it leaves this one.
        let fd = open_at(self.fd(), c".", libc::O_RDONLY | libc::O_DIRECTORY);
        if fd < 0 {
            return names;
        }
        let stream = unsafe { libc::fdopendir(fd) };
        if stream.is_null() {
            unsafe { libc::close(fd) };
            return names;
        }
        loop {
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if name != c"." && name != c".." {
                names.push(name.to_string_lossy().into_owned());
            }
        }
        unsafe { libc::closedir(stream) };
        names
    }

    pub fn open(&self, name: &str, flags: libc::c_int) -> io::Result<File> {
        match open_at(self.fd(), &c(name), flags) {
            fd if fd < 0 => Err(io::Error::last_os_error()),
            fd => Ok(unsafe { File::from_raw_fd(fd) }),
        }
    }

    /// What `name` is, found without following a link; None when nothing is there.
    pub fn kind(&self, name: &str) -> io::Result<Option<Kind>> {
        let mut found: libc::stat = unsafe { std::mem::zeroed() };
        let at = c(name);
        let flags = libc::AT_SYMLINK_NOFOLLOW;
        match check(unsafe { libc::fstatat(self.fd(), at.as_ptr(), &mut found, flags) }) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
            Ok(()) => Ok(Some(match found.st_mode & libc::S_IFMT {
                libc::S_IFLNK => Kind::Link,
                libc::S_IFREG => Kind::File,
                libc::S_IFDIR => Kind::Folder,
                _ => Kind::Other,
            })),
        }
    }

    /// Whether `name` is a symbolic link.
    pub fn is_link(&self, name: &str) -> bool {
        matches!(self.kind(name), Ok(Some(Kind::Link)))
    }

    /// The directory at `name`, made first when `make` and none is there; no link is followed.
    /// None when nothing is there and `make` is not set.
    pub fn enter(&self, name: &str, make: bool) -> io::Result<Option<Dir>> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY;
        let mut opened = self.open(name, flags);
        if make
            && opened
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            match self.mkdir(name) {
                Err(err) if err.kind() != io::ErrorKind::AlreadyExists => return Err(err),
                _ => opened = self.open(name, flags),
            }
        }
        match opened {
            Ok(file) => Ok(Some(Dir {
                file,
                path: self.path(name),
            })),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// The path of `name` for a message: a worker picks some names, so it prints escaped.
    fn printed(&self, name: &str) -> String {
        self.path(&shown(name.as_bytes()))
    }

    fn error(&self, name: &str, err: io::Error) -> String {
        format!("{}: {err}", self.printed(name))
    }

    /// The refusal of `name`, which is `what`. It asks for this whole directory to go: a path
    /// through it can be swapped for a link before anyone removes it.
    pub fn stray(&self, name: &str, what: &str) -> String {
        format!(
            "{} is {what}: remove all of {}",
            self.printed(name),
            self.path
        )
    }

    fn not_a_file(&self, name: &str) -> String {
        self.stray(name, "a link or not a plain file, as gate-lock keeps there")
    }

    /// The directory at `name`, None when nothing is there, and an error for anything else.
    pub fn dir(&self, name: &str) -> Result<Option<Dir>, String> {
        match self.open(name, libc::O_RDONLY | libc::O_DIRECTORY) {
            Ok(file) => Ok(Some(Dir {
                file,
                path: self.path(name),
            })),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) if matches!(err.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => {
                let path = self.path(name);
                Err(format!(
                    "{path} is a link or not a directory, as gate-lock keeps there: remove it"
                ))
            }
            Err(err) => Err(self.error(name, err)),
        }
    }

    /// The plain file at `name`, None when nothing is there, and an error for anything else.
    pub fn read(&self, name: &str) -> Result<Option<Plain>, String> {
        let mut file = match self.open(name, libc::O_RDONLY) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                return Err(self.not_a_file(name))
            }
            Err(err) => return Err(self.error(name, err)),
        };
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(self.not_a_file(name));
        }
        let mut bytes = Vec::new();
        // A lock's files are a line long.
        (&mut file)
            .take(4096)
            .read_to_end(&mut bytes)
            .map_err(|err| self.error(name, err))?;
        Ok(Some(Plain {
            text: String::from_utf8_lossy(&bytes)
                .trim_end_matches('\n')
                .to_owned(),
            mtime: seconds(&file).map_err(|err| self.error(name, err))?,
        }))
    }

    /// Write `text` to a new file at `name`: it fails when anything is there, so nothing planted
    /// there is written through.
    pub fn create(&self, name: &str, text: &str) -> io::Result<()> {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
        self.open(name, flags)?.write_all(text.as_bytes())
    }

    /// A new file at `name` that only its owner can read; it fails when anything is there.
    pub fn create_private(&self, name: &str) -> io::Result<File> {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC;
        let mode = 0o600 as libc::c_uint;
        match unsafe { libc::openat(self.fd(), c(name).as_ptr(), flags, mode) } {
            fd if fd < 0 => Err(io::Error::last_os_error()),
            fd => Ok(unsafe { File::from_raw_fd(fd) }),
        }
    }

    /// Set the modification time of the file at `name` to now, making an empty one if none is.
    pub fn touch(&self, name: &str) -> Result<(), String> {
        let file = match self.open(name, libc::O_WRONLY | libc::O_CREAT) {
            Ok(file) => file,
            // The directory was removed since it was opened.
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            // A link, a directory, and a FIFO no one reads.
            Err(err)
                if matches!(
                    err.raw_os_error(),
                    Some(libc::ELOOP | libc::EISDIR | libc::ENXIO)
                ) =>
            {
                return Err(self.not_a_file(name))
            }
            Err(err) => return Err(self.error(name, err)),
        };
        if !file.metadata().is_ok_and(|meta| meta.is_file()) {
            return Err(self.not_a_file(name));
        }
        file.set_modified(SystemTime::now())
            .map_err(|err| self.error(name, err))
    }

    pub fn mkdir(&self, name: &str) -> io::Result<()> {
        check(unsafe { libc::mkdirat(self.fd(), c(name).as_ptr(), 0o777) })
    }

    /// Remove the file or link at `name`; nothing there is a success.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        match check(unsafe { libc::unlinkat(self.fd(), c(name).as_ptr(), 0) }) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(self.error(name, err)),
            _ => Ok(()),
        }
    }

    /// Move `from` over `to`, both names in this directory: a link at `to` is replaced, not
    /// followed.
    pub fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        let (from, to) = (c(from), c(to));
        check(unsafe { libc::renameat(self.fd(), from.as_ptr(), self.fd(), to.as_ptr()) })
    }

    pub fn rmdir(&self, name: &str) -> io::Result<()> {
        check(unsafe { libc::unlinkat(self.fd(), c(name).as_ptr(), libc::AT_REMOVEDIR) })
    }
}

#[cfg(test)]
mod tests {
    use super::Dir;
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::{Path, PathBuf};

    fn scratch(test: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("nofollow-{test}-{}", std::process::id()));
        fs::create_dir_all(&path).expect("create the directory");
        path
    }

    fn open(path: &Path) -> Dir {
        Dir::root(&path.display().to_string()).expect("open the directory")
    }

    #[test]
    fn writes_through_nothing_planted_at_a_new_name() {
        let dir = scratch("create");
        fs::write(dir.join("target"), "kept\n").expect("write the target");
        fs::hard_link(dir.join("target"), dir.join("pid")).expect("plant the link");
        assert!(open(&dir).create("pid", "7\n").is_err());
        let target = fs::read_to_string(dir.join("target"));
        assert_eq!(target.ok().as_deref(), Some("kept\n"));
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn creates_a_private_file_only_where_nothing_is() {
        let dir = scratch("private");
        assert!(open(&dir).create_private("new").is_ok());
        let mode = fs::metadata(dir.join("new")).map(|found| found.permissions().mode());
        assert_eq!(mode.ok().map(|mode| mode & 0o777), Some(0o600));
        symlink(dir.join("absent"), dir.join("link")).expect("plant the link");
        for name in ["new", "link"] {
            assert!(open(&dir).create_private(name).is_err(), "{name}");
        }
        assert!(!dir.join("absent").exists());
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn makes_nothing_through_a_link_planted_at_a_directory_name() {
        let dir = scratch("enter");
        let (tree, outside) = (dir.join("tree"), dir.join("outside"));
        fs::create_dir_all(&tree).expect("create the tree");
        fs::create_dir_all(&outside).expect("create the outside");
        symlink(&outside, tree.join("d")).expect("plant the link");
        let root = open(&tree);
        assert!(root.enter("d", true).is_err());
        assert!(root.is_link("d"));
        assert_eq!(fs::read_dir(&outside).expect("list").count(), 0);
        assert!(root.enter("fresh", true).is_ok_and(|made| made.is_some()));
        assert!(root.enter("absent", false).is_ok_and(|made| made.is_none()));
        fs::remove_dir_all(&dir).expect("remove the directory");
    }

    #[test]
    fn lists_the_open_directory_after_a_link_took_its_path() {
        let dir = scratch("names");
        let (at, aside, other) = (dir.join("at"), dir.join("aside"), dir.join("other"));
        fs::create_dir(&at).expect("create the directory");
        fs::write(at.join("mine"), "").expect("write a file");
        fs::create_dir(&other).expect("create the other directory");
        fs::write(other.join("theirs"), "").expect("write the other file");
        let open = open(&at);
        fs::rename(&at, aside).expect("move the directory");
        symlink(&other, &at).expect("plant the link");
        // Twice: a listing leaves the next one at the top.
        assert_eq!(open.names(), ["mine"]);
        assert_eq!(open.names(), ["mine"]);
        fs::remove_dir_all(&dir).expect("remove the directory");
    }
}
