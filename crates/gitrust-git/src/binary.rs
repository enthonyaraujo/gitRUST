use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
};

use gitrust_core::changes::{BinaryDiff, DiffImage};
use image::{ImageFormat, ImageReader, Limits};

use super::{Builtin, GitCommandSpec, Runner};
use crate::{ChangePatch, ObjectId, model::strip_line_end};

const LIMIT: usize = 16 * 1024 * 1024;

impl Runner<'_> {
    pub(super) fn decorate_binary(
        &self,
        cwd: &Path,
        patch: &mut ChangePatch,
        worktree: Option<&Path>,
    ) {
        let Some(file) = patch.file.as_ref().filter(|file| file.binary) else {
            return;
        };
        let [before, after] = std::array::from_fn(|index| {
            if !matches!(file.modes[index], 0o100_644 | 0o100_755) {
                return (None, None);
            }
            let decoded = if index == 1 {
                worktree.map(|root| file_bytes(root, &patch.key.path))
            } else {
                None
            };
            let (size, content) = decoded.unwrap_or_else(|| self.blob(cwd, &file.objects[index]));
            (size, content.as_deref().and_then(decode))
        });
        let difference = before
            .1
            .as_ref()
            .zip(after.1.as_ref())
            .and_then(|(old, new)| difference(old, new));
        patch.media = Some(Arc::new(BinaryDiff {
            sizes: [before.0, after.0],
            images: [before.1, after.1],
            difference,
        }));
    }

    fn blob(&self, cwd: &Path, id: &ObjectId) -> (Option<u64>, Option<Vec<u8>>) {
        if id.as_str().bytes().all(|byte| byte == b'0') {
            return (None, None);
        }
        let size = self
            .checked_local(
                cwd,
                GitCommandSpec::new(Builtin::CatFile).args(["-s", "--", id.as_str()]),
            )
            .ok()
            .and_then(|out| {
                crate::model::decimal::<u64>(strip_line_end(&out.stdout).ok()?, "blob size").ok()
            });
        let data = size
            .filter(|&bytes| bytes <= LIMIT as u64)
            .and_then(|bytes| {
                let mut limits = self.limits;
                limits.stdout = limits.stdout.min(LIMIT);
                let out = self
                    .run(
                        Some(cwd),
                        GitCommandSpec::new(Builtin::CatFile).args(["blob", id.as_str()]),
                        &[],
                        limits,
                    )
                    .ok()?;
                (out.status.success() && out.stdout.len() as u64 == bytes).then_some(out.stdout)
            });
        (size, data)
    }
}

fn file_bytes(root: &Path, path: &Path) -> (Option<u64>, Option<Vec<u8>>) {
    let Some(file) = open_worktree_file(root, path) else {
        return (None, None);
    };
    let Ok(metadata) = file.metadata() else {
        return (None, None);
    };
    if !metadata.is_file() {
        return (None, None);
    }
    let size = metadata.len();
    if size > LIMIT as u64 {
        return (Some(size), None);
    }
    let mut data = Vec::new();
    if file
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut data)
        .is_err()
        || data.len() as u64 != size
    {
        return (Some(size), None);
    }
    (Some(size), Some(data))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_worktree_file(root: &Path, path: &Path) -> Option<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let parent = open_worktree_parent(root, path)?;
    openat(
        &parent,
        path.file_name()?,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()
    .map(File::from)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn open_worktree_parent(root: &Path, path: &Path) -> Option<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open, openat};
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut directory = open(root, flags, Mode::empty()).ok()?;
    let path = crate::RepoPath::new(path.to_owned()).ok()?;
    for part in path.as_path().parent()?.components() {
        directory = openat(&directory, part.as_os_str(), flags, Mode::empty()).ok()?;
    }
    Some(directory)
}

#[cfg(windows)]
pub(super) fn open_worktree_file(root: &Path, path: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let relative = crate::RepoPath::new(path.to_owned()).ok()?;
    let mut candidate = root.to_owned();
    for part in relative.as_path().components() {
        candidate.push(part);
        if std::fs::symlink_metadata(&candidate)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x0020_0000)
        .open(candidate)
        .ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn open_worktree_file(_root: &Path, _path: &Path) -> Option<File> {
    None
}

fn decode(bytes: &[u8]) -> Option<DiffImage> {
    if bytes.len() > LIMIT {
        return None;
    }
    let format = image::guess_format(bytes).ok()?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg) {
        return None;
    }
    let bounded_reader = || {
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(LIMIT as u64);
        reader.limits(limits);
        reader
    };
    let (width, height) = bounded_reader().into_dimensions().ok()?;
    let size = [usize::try_from(width).ok()?, usize::try_from(height).ok()?];
    if checked_pixels(size)? == 0 {
        return None;
    }
    let reader = bounded_reader();
    let rgba = reader.decode().ok()?.into_rgba8().into_raw().into();
    Some(DiffImage { size, rgba })
}

fn checked_pixels([width, height]: [usize; 2]) -> Option<usize> {
    width
        .checked_mul(height)?
        .checked_mul(4)
        .filter(|&bytes| bytes <= LIMIT)
}

fn difference(old: &DiffImage, new: &DiffImage) -> Option<DiffImage> {
    let size = std::array::from_fn(|index| old.size[index].max(new.size[index]));
    let mut pixels = Vec::with_capacity(checked_pixels(size)?);
    let pixel = |image: &DiffImage, x: usize, y: usize, channel: usize| {
        if x >= image.size[0] || y >= image.size[1] {
            return 0;
        }
        let base = (y * image.size[0] + x) * 4;
        let alpha = u16::from(image.rgba[base + 3]);
        u8::try_from(u16::from(image.rgba[base + channel]) * alpha / 255).unwrap_or_default()
    };
    for y in 0..size[1] {
        for x in 0..size[0] {
            for channel in 0..3 {
                pixels.push(pixel(old, x, y, channel).abs_diff(pixel(new, x, y, channel)));
            }
            pixels.push(255);
        }
    }
    Some(DiffImage {
        size,
        rgba: pixels.into(),
    })
}
