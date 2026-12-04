//! Linux read validation cache. Any missed watch registration forces a full walk.

use std::{
    fs::{self, File},
    io::{self, Read},
    mem::MaybeUninit,
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
};

use rustix::{
    fd::OwnedFd,
    fs::{Mode, OFlags, inotify, open, statfs},
    io::Errno,
};
use sha2::{Digest as _, Sha256};

use super::{CONFIG_BYTES, ConfigInspection, GitError, required_regular};

const MAX_WATCHED_DIRECTORIES: u16 = 1024;

#[derive(Debug)]
pub(crate) struct CachedRead {
    pub(super) stamp: ConfigStamp,
    pub(super) watch: MetadataWatch,
    pub(super) config: ConfigInspection,
    pub(super) format: &'static str,
    pub(super) width: usize,
}

impl CachedRead {
    pub(crate) fn new(
        stamp: ConfigStamp,
        watch: MetadataWatch,
        config: ConfigInspection,
        format: &'static str,
        width: usize,
    ) -> Self {
        Self {
            stamp,
            watch,
            config,
            format,
            width,
        }
    }

    pub(crate) fn validated(
        &self,
        stamp: &ConfigStamp,
    ) -> Option<(ConfigInspection, &'static str, usize)> {
        (self.stamp == *stamp && self.watch.is_clean()).then_some((
            self.config,
            self.format,
            self.width,
        ))
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ConfigStamp(Vec<(PathBuf, FileStamp)>);

#[derive(Debug, Eq, PartialEq)]
struct FileStamp {
    attributes: [u64; 3],
    timestamps: [i64; 4],
    digest: [u8; 32],
}

impl ConfigStamp {
    pub(crate) fn read(paths: &[PathBuf], head: PathBuf) -> Result<Self, GitError> {
        paths
            .iter()
            .cloned()
            .chain([head])
            .map(|path| {
                let disk = required_regular(&path)?;
                let file = open(
                    &path,
                    OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW,
                    Mode::empty(),
                )
                .map(File::from)
                .map_err(|error| GitError::io(io::Error::from(error)))?;
                let before = file.metadata().map_err(GitError::io)?;
                if !before.is_file() || attributes(&disk) != attributes(&before) {
                    return Err(GitError::StaleSnapshot);
                }
                let mut bytes = Vec::new();
                (&file)
                    .take(CONFIG_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .map_err(GitError::io)?;
                if bytes.len() as u64 > CONFIG_BYTES {
                    return Err(GitError::security("oversized repository control file"));
                }
                let after = required_regular(&path)?;
                if attributes(&before) != attributes(&after)
                    || timestamps(&before) != timestamps(&after)
                {
                    return Err(GitError::StaleSnapshot);
                }
                Ok((
                    path,
                    FileStamp {
                        attributes: attributes(&after),
                        timestamps: timestamps(&after),
                        digest: Sha256::digest(bytes).into(),
                    },
                ))
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

fn attributes(meta: &fs::Metadata) -> [u64; 3] {
    [meta.dev(), meta.ino(), meta.len()]
}

fn timestamps(meta: &fs::Metadata) -> [i64; 4] {
    [
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ]
}

#[derive(Debug)]
pub(crate) struct MetadataWatch {
    fd: OwnedFd,
    count: u16,
}

impl MetadataWatch {
    pub(crate) fn new() -> Option<Self> {
        let fd =
            inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC).ok()?;
        Some(Self { fd, count: 0 })
    }

    pub(crate) fn observe(watch: &mut Option<Self>, path: &Path) {
        if watch.as_mut().is_some_and(|watch| !watch.add(path)) {
            *watch = None;
        }
    }

    fn add(&mut self, path: &Path) -> bool {
        // Local filesystems with inotify support, from linux/magic.h.
        const LOCAL_FILESYSTEMS: [u32; 4] = [0xEF53, 0x9123_683E, 0x5846_5342, 0x0102_1994];
        if self.count >= MAX_WATCHED_DIRECTORIES
            || !statfs(path).is_ok_and(|stat| {
                u32::try_from(stat.f_type).is_ok_and(|magic| LOCAL_FILESYSTEMS.contains(&magic))
            })
        {
            return false;
        }
        let flags = inotify::WatchFlags::CREATE
            | inotify::WatchFlags::DELETE
            | inotify::WatchFlags::MOVE
            | inotify::WatchFlags::DELETE_SELF
            | inotify::WatchFlags::MOVE_SELF
            | inotify::WatchFlags::ATTRIB
            | inotify::WatchFlags::DONT_FOLLOW
            | inotify::WatchFlags::ONLYDIR;
        if inotify::add_watch(&self.fd, path, flags).is_err() {
            return false;
        }
        self.count += 1;
        true
    }

    pub(crate) fn observe_config(watch: &mut Option<Self>, path: &Path) {
        let flags = inotify::WatchFlags::MODIFY
            | inotify::WatchFlags::ATTRIB
            | inotify::WatchFlags::DELETE_SELF
            | inotify::WatchFlags::MOVE_SELF
            | inotify::WatchFlags::DONT_FOLLOW;
        if watch
            .as_ref()
            .is_some_and(|watch| inotify::add_watch(&watch.fd, path, flags).is_err())
        {
            *watch = None;
        }
    }

    pub(crate) fn is_clean(&self) -> bool {
        let mut buffer = [MaybeUninit::uninit(); 512];
        matches!(
            inotify::Reader::new(&self.fd, &mut buffer).next(),
            Err(Errno::AGAIN)
        )
    }
}
