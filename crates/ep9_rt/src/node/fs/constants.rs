//! `fs.constants`: the numbers of node 24.22.1 on each system, in its order.

use ep9_vm::{Cx, JsResult, Local, PropertyDescriptor};

/// The system does not have the constant.
const NONE: i32 = -1;
const ARM: bool = cfg!(target_arch = "aarch64");

/// The names, in one text: a table of pointers costs time at each start of the program, also of one that
/// does not use `node:fs` (the loader of the system writes each pointer).
const NAMES: &str = "\
    UV_FS_SYMLINK_DIR UV_FS_SYMLINK_JUNCTION O_RDONLY O_WRONLY O_RDWR UV_DIRENT_UNKNOWN \
    UV_DIRENT_FILE UV_DIRENT_DIR UV_DIRENT_LINK UV_DIRENT_FIFO UV_DIRENT_SOCKET UV_DIRENT_CHAR \
    UV_DIRENT_BLOCK S_IFMT S_IFREG S_IFDIR S_IFCHR S_IFBLK S_IFIFO S_IFLNK S_IFSOCK O_CREAT O_EXCL \
    UV_FS_O_FILEMAP UV_FS_O_TEMPORARY UV_FS_O_SHORT_LIVED UV_FS_O_SEQUENTIAL UV_FS_O_RANDOM \
    O_NOCTTY O_TRUNC O_APPEND O_DIRECTORY O_NOATIME O_NOFOLLOW O_SYNC O_DSYNC O_SYMLINK O_DIRECT \
    O_NONBLOCK S_IRWXU S_IRUSR S_IWUSR S_IXUSR S_IRWXG S_IRGRP S_IWGRP S_IXGRP S_IRWXO S_IROTH \
    S_IWOTH S_IXOTH F_OK R_OK W_OK X_OK UV_FS_COPYFILE_EXCL COPYFILE_EXCL UV_FS_COPYFILE_FICLONE \
    COPYFILE_FICLONE UV_FS_COPYFILE_FICLONE_FORCE COPYFILE_FICLONE_FORCE";

/// The number of each name on macOS, on Linux, on Windows.
#[rustfmt::skip]
const NUMBERS: [(i32, i32, i32); 61] = [
    (1, 1, 1), // UV_FS_SYMLINK_DIR
    (2, 2, 2), // UV_FS_SYMLINK_JUNCTION
    (0, 0, 0), // O_RDONLY
    (1, 1, 1), // O_WRONLY
    (2, 2, 2), // O_RDWR
    (0, 0, 0), // UV_DIRENT_UNKNOWN
    (1, 1, 1), // UV_DIRENT_FILE
    (2, 2, 2), // UV_DIRENT_DIR
    (3, 3, 3), // UV_DIRENT_LINK
    (4, 4, 4), // UV_DIRENT_FIFO
    (5, 5, 5), // UV_DIRENT_SOCKET
    (6, 6, 6), // UV_DIRENT_CHAR
    (7, 7, 7), // UV_DIRENT_BLOCK
    (0xf000, 0xf000, 0xf000), // S_IFMT
    (0x8000, 0x8000, 0x8000), // S_IFREG
    (0x4000, 0x4000, 0x4000), // S_IFDIR
    (0x2000, 0x2000, 0x2000), // S_IFCHR
    (0x6000, 0x6000, NONE), // S_IFBLK
    (0x1000, 0x1000, 0x1000), // S_IFIFO
    (0xa000, 0xa000, 0xa000), // S_IFLNK
    (0xc000, 0xc000, NONE), // S_IFSOCK
    (512, 64, 256), // O_CREAT
    (2048, 128, 1024), // O_EXCL
    (0, 0, 0x20000000), // UV_FS_O_FILEMAP
    (0, 0, 64), // UV_FS_O_TEMPORARY
    (0, 0, 0x1000), // UV_FS_O_SHORT_LIVED
    (0, 0, 32), // UV_FS_O_SEQUENTIAL
    (0, 0, 16), // UV_FS_O_RANDOM
    (0x20000, 256, NONE), // O_NOCTTY
    (1024, 512, 512), // O_TRUNC
    (8, 1024, 8), // O_APPEND
    (0x100000, if ARM { 0x4000 } else { 0x10000 }, NONE), // O_DIRECTORY
    (NONE, 0x40000, NONE), // O_NOATIME
    (256, if ARM { 0x8000 } else { 0x20000 }, NONE), // O_NOFOLLOW
    (128, 0x101000, NONE), // O_SYNC
    (0x400000, 0x1000, NONE), // O_DSYNC
    (0x200000, NONE, NONE), // O_SYMLINK
    (NONE, if ARM { 0x10000 } else { 0x4000 }, NONE), // O_DIRECT
    (4, 2048, NONE), // O_NONBLOCK
    (448, 448, NONE), // S_IRWXU
    (256, 256, 256), // S_IRUSR
    (128, 128, 128), // S_IWUSR
    (64, 64, NONE), // S_IXUSR
    (56, 56, NONE), // S_IRWXG
    (32, 32, NONE), // S_IRGRP
    (16, 16, NONE), // S_IWGRP
    (8, 8, NONE), // S_IXGRP
    (7, 7, NONE), // S_IRWXO
    (4, 4, NONE), // S_IROTH
    (2, 2, NONE), // S_IWOTH
    (1, 1, NONE), // S_IXOTH
    (0, 0, 0), // F_OK
    (4, 4, 4), // R_OK
    (2, 2, 2), // W_OK
    (1, 1, 1), // X_OK
    (1, 1, 1), // UV_FS_COPYFILE_EXCL
    (1, 1, 1), // COPYFILE_EXCL
    (2, 2, 2), // UV_FS_COPYFILE_FICLONE
    (2, 2, 2), // COPYFILE_FICLONE
    (4, 4, 4), // UV_FS_COPYFILE_FICLONE_FORCE
    (4, 4, 4), // COPYFILE_FICLONE_FORCE
];

/// The names that this system has, and their numbers.
fn numbers() -> impl Iterator<Item = (&'static str, i32)> {
    let here = NAMES.split(' ').zip(NUMBERS);
    here.map(|(name, (mac, linux, windows))| {
        let n = if cfg!(target_os = "macos") {
            mac
        } else if cfg!(windows) {
            windows
        } else {
            linux
        };
        (name, n)
    })
    .filter(|&(_, n)| n != NONE)
}

/// The names of `fs.constants` on this system.
pub(in crate::node) fn names() -> Vec<&'static str> {
    numbers().map(|(name, _)| name).collect()
}

/// The object `fs.constants`: no prototype, as node's.
pub(in crate::node) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object_with_proto(Local::null());
    for (name, n) in numbers() {
        let row = PropertyDescriptor::data(Local::int32(n), false, true, false);
        cx.define_property_or_throw(o, name, row)?;
    }
    Ok(o.into())
}
