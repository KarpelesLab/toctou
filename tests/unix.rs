//! Lookups under a directory, on Linux and macOS: every test runs with the
//! kernel's lookup where there is one, and with the userspace walk.

#![cfg(unix)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use toctou::oscall::{ErrorKind, OwnedHandle};
use toctou::{Dir, Error, OpenOptions, Resolve, Scope, Symlinks, check};

/// A directory of its own for a test, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "toctou-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            name
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn link(&self, target: impl AsRef<Path>, rel: &str) {
        symlink(target, self.path(rel)).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The two ways a lookup is done.
const MODES: [Resolve; 2] = [Resolve::new(), Resolve::new().userspace(true)];

fn content(handle: OwnedHandle) -> String {
    let mut file = File::from(OwnedFd::from(handle));
    let mut s = String::new();
    file.read_to_string(&mut s).unwrap();
    s
}

fn kind<T: std::fmt::Debug>(result: toctou::Result<T>) -> ErrorKind {
    result.unwrap_err().kind()
}

/// `root` holds `inside`, `sub/file`, `etc/passwd` (the "passwd" of the
/// root); `outside` holds `passwd`, which no lookup under `root` may reach
/// unless unrestricted.
fn tree() -> (Scratch, Scratch) {
    let root = Scratch::new("root");
    let outside = Scratch::new("outside");
    root.write("inside", "inside");
    root.write("sub/file", "sub file");
    root.write("etc/passwd", "root passwd");
    outside.write("passwd", "OUTSIDE");
    (root, outside)
}

#[test]
fn plain_lookups() {
    let (root, _outside) = tree();
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        assert_eq!(content(dir.open_file("inside").unwrap()), "inside");
        assert_eq!(content(dir.open_file("sub/file").unwrap()), "sub file");
        assert_eq!(content(dir.open_file("./sub//file").unwrap()), "sub file");
        assert_eq!(content(dir.open_file("sub/../inside").unwrap()), "inside");
        assert_eq!(kind(dir.open_file("")), ErrorKind::NotFound);
        assert_eq!(kind(dir.open_file("missing")), ErrorKind::NotFound);
        assert_eq!(kind(dir.open_file("inside/")), ErrorKind::NotADirectory);
        assert_eq!(kind(dir.open_file("inside/x")), ErrorKind::NotADirectory);
        let sub = dir.open_dir("sub").unwrap();
        assert_eq!(content(sub.open_file("file").unwrap()), "sub file");
        assert_eq!(kind(dir.open_dir("inside")), ErrorKind::NotADirectory);
        // The directory itself, with `.` or a trailing separator.
        assert!(dir.open_dir(".").unwrap().metadata().unwrap().is_dir());
        assert!(dir.open_dir("sub/").unwrap().metadata().unwrap().is_dir());
    }
}

#[test]
fn dotdot_and_absolute_paths() {
    let (root, _outside) = tree();
    for mode in MODES {
        let dir = Dir::open(&root.path("sub")).unwrap();

        let beneath = dir.try_clone().unwrap().with_resolve(mode);
        assert_eq!(
            kind(beneath.open_file("../inside")),
            ErrorKind::CrossesDevices
        );
        assert_eq!(
            kind(beneath.open_file("/etc/passwd")),
            ErrorKind::CrossesDevices
        );

        let root_dir = Dir::open(&root.0).unwrap();
        let in_root = root_dir.with_resolve(mode.scope(Scope::InRoot));
        assert_eq!(
            content(in_root.open_file("/etc/passwd").unwrap()),
            "root passwd"
        );
        assert_eq!(
            content(in_root.open_file("../../etc/passwd").unwrap()),
            "root passwd"
        );
        assert_eq!(
            content(in_root.open_file("sub/../../inside").unwrap()),
            "inside"
        );

        let unrestricted = dir.with_resolve(mode.scope(Scope::Unrestricted));
        assert_eq!(
            content(unrestricted.open_file("../inside").unwrap()),
            "inside"
        );
        let absolute = root.path("inside");
        assert_eq!(
            content(unrestricted.open_file(&absolute).unwrap()),
            "inside"
        );
    }
}

#[test]
fn escaping_links() {
    let (root, outside) = tree();
    root.link(&outside.0, "abs");
    root.link("../../", "up");
    root.link(outside.path("passwd"), "passwd-link");
    for mode in MODES {
        let beneath = Dir::open(&root.0).unwrap().with_resolve(mode);
        assert_eq!(
            kind(beneath.open_file("abs/passwd")),
            ErrorKind::CrossesDevices
        );
        assert_eq!(
            kind(beneath.open_file("passwd-link")),
            ErrorKind::CrossesDevices
        );
        assert_eq!(kind(beneath.open_file("up/x")), ErrorKind::CrossesDevices);

        // In the root, an absolute target starts from the root: `abs` is
        // `<root><outside path>`, which does not exist there.
        let in_root = beneath
            .try_clone()
            .unwrap()
            .with_resolve(mode.scope(Scope::InRoot));
        assert_eq!(kind(in_root.open_file("abs/passwd")), ErrorKind::NotFound);
        assert_eq!(
            content(in_root.open_file("up/etc/passwd").unwrap()),
            "root passwd"
        );

        let unrestricted = beneath.with_resolve(mode.scope(Scope::Unrestricted));
        assert_eq!(
            content(unrestricted.open_file("abs/passwd").unwrap()),
            "OUTSIDE"
        );
        assert_eq!(
            content(unrestricted.open_file("passwd-link").unwrap()),
            "OUTSIDE"
        );
    }
}

#[test]
fn symlink_policies() {
    let (root, _outside) = tree();
    root.link("sub/file", "file-link");
    root.link("sub", "dir-link");
    root.link("missing", "dangling");
    root.link("loop-b", "loop-a");
    root.link("loop-a", "loop-b");
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap();

        let follow = dir.try_clone().unwrap().with_resolve(mode);
        assert_eq!(content(follow.open_file("file-link").unwrap()), "sub file");
        assert_eq!(
            content(follow.open_file("dir-link/file").unwrap()),
            "sub file"
        );
        assert!(follow.open_dir("dir-link").is_ok());
        assert_eq!(kind(follow.open_file("dangling")), ErrorKind::NotFound);
        assert_eq!(kind(follow.open_file("loop-a")), ErrorKind::FilesystemLoop);
        assert!(follow.metadata_at("file-link").unwrap().is_file());

        let no_last = dir
            .try_clone()
            .unwrap()
            .with_resolve(mode.symlinks(Symlinks::NoFollowLast));
        assert_eq!(
            kind(no_last.open_file("file-link")),
            ErrorKind::FilesystemLoop
        );
        assert_eq!(
            content(no_last.open_file("dir-link/file").unwrap()),
            "sub file"
        );
        assert!(no_last.metadata_at("file-link").unwrap().is_symlink());
        assert_eq!(
            kind(no_last.open_dir("dir-link")),
            ErrorKind::FilesystemLoop
        );
        // A trailing `/.` makes the link a directory on the way.
        assert!(no_last.open_dir("dir-link/.").is_ok());

        let deny = dir.with_resolve(mode.symlinks(Symlinks::Deny));
        assert_eq!(kind(deny.open_file("file-link")), ErrorKind::FilesystemLoop);
        assert_eq!(
            kind(deny.open_file("dir-link/file")),
            ErrorKind::FilesystemLoop
        );
        assert_eq!(
            kind(deny.metadata_at("file-link")),
            ErrorKind::FilesystemLoop
        );
        assert_eq!(content(deny.open_file("sub/file").unwrap()), "sub file");
        // Operations on the name itself never follow it.
        assert!(deny.symlink_metadata("file-link").unwrap().is_symlink());
        assert_eq!(deny.read_link("file-link").unwrap(), b"sub/file");
    }
}

#[test]
fn creating_files() {
    let (root, outside) = tree();
    root.link(outside.path("new"), "escape");
    root.link("sub/created", "inner");
    for (i, mode) in MODES.into_iter().enumerate() {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        let name = format!("new-{i}");
        let mut file = File::from(OwnedFd::from(dir.create_file(&name, 0o640).unwrap()));
        file.write_all(b"new").unwrap();
        let metadata = fs::metadata(root.path(&name)).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o640 & !umask());
        assert_eq!(
            kind(dir.create_file(&name, 0o600)),
            ErrorKind::AlreadyExists
        );
        // A dangling link is a name like any other for create_new.
        assert_eq!(
            kind(dir.create_file("escape", 0o600)),
            ErrorKind::AlreadyExists
        );

        // Creating through a link: only where it stays inside.
        let create = OpenOptions::new().write(true).create(true);
        assert_eq!(
            kind(dir.open_with("escape", &create)),
            ErrorKind::CrossesDevices
        );
        assert!(!outside.path("new").exists());
        dir.open_with("inner", &create).unwrap();
        assert!(root.path("sub/created").exists());
        fs::remove_file(root.path("sub/created")).unwrap();

        assert_eq!(
            kind(dir.open_with("x", &OpenOptions::new())),
            ErrorKind::InvalidInput
        );
    }
}

fn umask() -> u32 {
    let probe = Scratch::new("umask");
    fs::File::create(probe.path("f")).unwrap();
    // `File::create` asks for 0o666.
    0o666 & !fs::metadata(probe.path("f")).unwrap().permissions().mode() & 0o777
}

#[test]
fn operations_on_names() {
    let (root, outside) = tree();
    root.link(&outside.0, "abs");
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        dir.create_dir("made", 0o700).unwrap();
        dir.create_dir("made/deeper/", 0o700).unwrap();
        assert!(root.path("made/deeper").is_dir());
        dir.symlink("../inside", "made/link").unwrap();
        assert_eq!(dir.read_link("made/link").unwrap(), b"../inside");
        dir.rename("made/link", &dir, "made/renamed").unwrap();
        dir.hard_link("inside", &dir, "made/hard").unwrap();
        assert_eq!(
            fs::read_to_string(root.path("made/hard")).unwrap(),
            "inside"
        );
        dir.remove_file("made/renamed").unwrap();
        dir.remove_file("made/hard").unwrap();
        dir.remove_dir("made/deeper").unwrap();
        dir.remove_dir("made").unwrap();
        assert!(!root.path("made").exists());

        // The directory of the name is looked up like anything else.
        assert_eq!(
            kind(dir.remove_file("abs/passwd")),
            ErrorKind::CrossesDevices
        );
        assert_eq!(kind(dir.remove_file("../x")), ErrorKind::CrossesDevices);
        assert!(outside.path("passwd").exists());
        assert_eq!(kind(dir.remove_file("sub/..")), ErrorKind::InvalidInput);
        assert_eq!(kind(dir.create_dir(".", 0o700)), ErrorKind::InvalidInput);
    }
}

#[test]
fn checks_on_what_was_opened() {
    let (root, _outside) = tree();
    fs::hard_link(root.path("inside"), root.path("second-name")).unwrap();
    let uid = fs::metadata(&root.0).unwrap().uid_of();
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        let plain = (check::is_file(), check::single_link(), check::owned_by(uid));
        dir.open_with("sub/file", &OpenOptions::new().read(true).check(&plain))
            .unwrap();
        let error = dir
            .open_with("inside", &OpenOptions::new().read(true).check(&plain))
            .unwrap_err();
        assert_eq!(
            error.check_failure().unwrap().reason(),
            "has more than one hard link"
        );
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        let error = dir
            .open_with(
                "sub",
                &OpenOptions::new().read(true).check(&check::is_file()),
            )
            .unwrap_err();
        assert!(matches!(error, Error::Check(_)));
        assert!(
            dir.open_dir_with("sub", &OpenOptions::new().check(&check::owned_by(uid + 1)))
                .is_err()
        );
        dir.check(&check::is_dir()).unwrap();
    }
}

#[test]
fn checks_on_every_directory() {
    let (root, _outside) = tree();
    root.write("open/closed/file", "deep");
    root.link("open/closed", "via-link");
    fs::set_permissions(root.path("open"), fs::Permissions::from_mode(0o777)).unwrap();
    fs::set_permissions(root.path("open/closed"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o755)).unwrap();
    let uid = fs::metadata(&root.0).unwrap().uid_of();
    let trusted = check::trusted_dir(uid);
    let options = OpenOptions::new().read(true).check_dirs(&trusted);
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        dir.open_with("sub/file", &options).unwrap();
        let error = dir.open_with("open/closed/file", &options).unwrap_err();
        assert_eq!(
            error.check_failure().unwrap().reason(),
            "directory writable by others than its owner"
        );
        // Through a link, the directories the link leads through count.
        assert!(dir.open_with("via-link/file", &options).is_err());
        // From a trusted starting point below it, the open one is not seen.
        let closed = dir.open_dir("open/closed").unwrap();
        assert_eq!(content(closed.open_with("file", &options).unwrap()), "deep");
        drop(closed);
        // A detour through `..` still goes through it.
        assert!(dir.open_with("sub/../open/closed/file", &options).is_err());
    }
}

/// Linux only: elsewhere files are opened through `oscall::fs::open_at`,
/// which cannot ask for `O_NONBLOCK` yet.
#[cfg(target_os = "linux")]
#[test]
fn fifo_does_not_block_the_open() {
    let (root, _outside) = tree();
    toctou::oscall::fs::unix::mkfifo(&root.path("fifo"), 0o600).unwrap();
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        let start = Instant::now();
        let error = dir
            .open_with(
                "fifo",
                &OpenOptions::new().read(true).check(&check::is_file()),
            )
            .unwrap_err();
        assert!(matches!(error, Error::Check(_)));
        // Opened for reading, with no writer: it would block forever.
        assert!(dir.open_file("fifo").is_ok());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn same_mount() {
    if !Path::new("/proc/self/status").exists() {
        return;
    }
    for mode in MODES {
        let dir = Dir::open("/").unwrap().with_resolve(mode.same_mount(true));
        assert_eq!(
            kind(dir.open_file("proc/self/status")),
            ErrorKind::CrossesDevices
        );
        let dir = dir.with_resolve(mode);
        assert!(dir.open_file("proc/self/status").is_ok());
    }
}

/// Magic links are refused by the kernel, and read as ordinary paths (then
/// confined like any other) by the walk.
#[cfg(target_os = "linux")]
#[test]
fn magic_links_are_not_followed_as_such() {
    let (_root, outside) = tree();
    let held = File::open(outside.path("passwd")).unwrap();
    let fd = std::os::fd::AsRawFd::as_raw_fd(&held);
    for mode in MODES {
        let proc_dir = Dir::open("/proc").unwrap().with_resolve(mode);
        let path = format!("self/fd/{fd}");
        let kind = kind(proc_dir.open_file(&path));
        assert!(
            matches!(kind, ErrorKind::FilesystemLoop | ErrorKind::CrossesDevices),
            "{kind:?}"
        );
        // Unrestricted, the walk follows the path the link reads as; the
        // kernel still refuses the magic link itself.
        let unrestricted = proc_dir.with_resolve(mode.scope(Scope::Unrestricted));
        match unrestricted.open_file(&path) {
            Ok(handle) => assert_eq!(content(handle), "OUTSIDE"),
            Err(e) => assert_eq!(e.kind(), ErrorKind::FilesystemLoop),
        }
    }
}

/// A thread keeps replacing a directory with a link out of the root, and
/// back: no lookup under the root may ever open what is outside.
#[test]
fn race_against_a_swapped_link() {
    let (root, outside) = tree();
    root.write("swap/passwd", "inside swap");
    let stop = Arc::new(AtomicBool::new(false));
    let swapper = {
        let stop = stop.clone();
        let swap = root.path("swap");
        let real = root.path("swap-real");
        let link = root.path("swap-link");
        let outside = outside.0.clone();
        std::thread::spawn(move || {
            fs::rename(&swap, &real).unwrap();
            symlink(&outside, &link).unwrap();
            fs::rename(&real, &swap).unwrap();
            while !stop.load(Ordering::Relaxed) {
                // Swap the directory out and the link in, then back.
                fs::rename(&swap, &real).unwrap();
                fs::rename(&link, &swap).unwrap();
                fs::rename(&swap, &link).unwrap();
                fs::rename(&real, &swap).unwrap();
            }
        })
    };
    // The control: an ordinary open of the same path does get out, or the
    // race is not being run at all.
    let naive = root.path("swap/passwd");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut escaped = false;
    while !escaped && Instant::now() < deadline {
        escaped = fs::read_to_string(&naive).is_ok_and(|s| s == "OUTSIDE");
    }
    assert!(escaped, "the swapper never won against an ordinary open");

    let mut seen_inside = 0;
    for mode in MODES {
        let dir = Dir::open(&root.0).unwrap().with_resolve(mode);
        for _ in 0..20_000 {
            if let Ok(handle) = dir.open_file("swap/passwd") {
                let read = content(handle);
                assert_ne!(read, "OUTSIDE", "escaped the root under {mode:?}");
                seen_inside += 1;
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    swapper.join().unwrap();
    assert!(seen_inside > 0);
}

trait UidOf {
    fn uid_of(&self) -> u32;
}

impl UidOf for fs::Metadata {
    fn uid_of(&self) -> u32 {
        std::os::unix::fs::MetadataExt::uid(self)
    }
}
