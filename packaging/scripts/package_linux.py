#!/usr/bin/env python3
"""Reproducibly assemble Linux Tier 1 release artifacts for gitRUST."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

from collect_notices import collect_all
from generate_sbom import build_spdx_document, sha256_file


MAX_BINARY_BYTES = 30_000_000
ICON_SIZES = (16, 32, 48, 64, 128, 256, 512)
DEFAULT_SOURCE_DATE_EPOCH = 1796601600  # 2026-12-07T00:00:00Z


def read_workspace_version(workspace_root: Path) -> str:
    cargo_toml = (workspace_root / "Cargo.toml").read_text(encoding="utf-8")
    in_pkg = False
    for line in cargo_toml.splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            in_pkg = stripped == "[workspace.package]"
            continue
        if in_pkg:
            match = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
            if match:
                return match.group(1)
    raise RuntimeError("Could not read [workspace.package].version from Cargo.toml.")


def semver_to_tilde(version: str) -> str:
    """Convert SemVer pre-release hyphen to tilde so pre-releases sort below final 1.0.0."""
    if "-" in version:
        base, pre = version.split("-", 1)
        return f"{base}~{pre}"
    return version


def validate_desktop_and_appstream(workspace_root: Path, require_validators: bool) -> None:
    desktop = workspace_root / "packaging" / "linux" / "gitrust.desktop"
    metainfo = (
        workspace_root
        / "packaging"
        / "linux"
        / "io.github.enthonyaraujo.gitrust.metainfo.xml"
    )

    desktop_validator = shutil.which("desktop-file-validate")
    if desktop_validator:
        subprocess.run([desktop_validator, str(desktop)], check=True)
    elif require_validators:
        raise RuntimeError("desktop-file-validate is required but not installed.")

    appstream_validator = shutil.which("appstreamcli")
    if appstream_validator:
        subprocess.run(
            [appstream_validator, "validate", "--pedantic", "--no-net", str(metainfo)],
            check=True,
        )
    elif require_validators:
        raise RuntimeError("appstreamcli is required but not installed.")


def normalize_tree_mtimes(root: Path, epoch: int) -> None:
    for path in sorted(root.rglob("*"), reverse=True):
        if path.is_symlink():
            continue
        os.utime(path, (epoch, epoch))
    os.utime(root, (epoch, epoch))


def populate_stage_tree(
    workspace_root: Path,
    binary_path: Path,
    notices_dir: Path,
    stage_dir: Path,
    epoch: int,
) -> None:
    if stage_dir.exists():
        shutil.rmtree(stage_dir)

    bin_dst = stage_dir / "bin" / "gitrust"
    bin_dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(binary_path, bin_dst)
    bin_dst.chmod(0o755)

    linux_dir = workspace_root / "packaging" / "linux"

    desktop_dst = stage_dir / "share" / "applications" / "gitrust.desktop"
    desktop_dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(linux_dir / "gitrust.desktop", desktop_dst)
    desktop_dst.chmod(0o644)

    metainfo_dst = (
        stage_dir / "share" / "metainfo" / "io.github.enthonyaraujo.gitrust.metainfo.xml"
    )
    metainfo_dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(linux_dir / "io.github.enthonyaraujo.gitrust.metainfo.xml", metainfo_dst)
    metainfo_dst.chmod(0o644)

    svg_src = linux_dir / "icons" / "hicolor" / "scalable" / "apps" / "gitrust.svg"
    svg_dst = stage_dir / "share" / "icons" / "hicolor" / "scalable" / "apps" / "gitrust.svg"
    svg_dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(svg_src, svg_dst)
    svg_dst.chmod(0o644)

    for size in ICON_SIZES:
        rel = Path("icons") / "hicolor" / f"{size}x{size}" / "apps" / "gitrust.png"
        dst = stage_dir / "share" / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(linux_dir / rel, dst)
        dst.chmod(0o644)

    licenses_dst = stage_dir / "share" / "licenses" / "gitrust"
    shutil.copytree(notices_dir, licenses_dst)
    for item in licenses_dst.rglob("*"):
        if item.is_dir():
            item.chmod(0o755)
        elif item.is_file():
            item.chmod(0o644)

    normalize_tree_mtimes(stage_dir, epoch)


def build_deterministic_targz(
    entries: list[tuple[str, bytes | None, int, str | None]],
    epoch: int,
) -> bytes:
    """Create a byte-deterministic gzip-compressed GNU tar archive in memory.

    Each entry is (arcname, data_bytes_or_None_for_dir, mode, symlink_target_or_None).
    """
    buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buf, mtime=0, compresslevel=6) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.GNU_FORMAT) as tar:
            for arcname, data, mode, linkname in sorted(entries, key=lambda item: item[0]):
                info = tarfile.TarInfo(name=arcname)
                info.uid = 0
                info.gid = 0
                info.uname = "root"
                info.gname = "root"
                info.mtime = epoch
                info.mode = mode
                if linkname is not None:
                    info.type = tarfile.SYMTYPE
                    info.linkname = linkname
                    info.size = 0
                    tar.addfile(info)
                elif data is None:
                    info.type = tarfile.DIRTYPE
                    info.size = 0
                    tar.addfile(info)
                else:
                    info.type = tarfile.REGTYPE
                    info.size = len(data)
                    tar.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def collect_tar_entries(base_dir: Path, prefix: str) -> list[tuple[str, bytes | None, int, str | None]]:
    entries: list[tuple[str, bytes | None, int, str | None]] = []
    if prefix:
        entries.append((prefix.rstrip("/") + "/", None, 0o755, None))
    for path in sorted(base_dir.rglob("*")):
        rel = path.relative_to(base_dir).as_posix()
        arcname = f"{prefix.rstrip('/')}/{rel}" if prefix else f"./{rel}"
        if path.is_symlink():
            entries.append((arcname, None, 0o777, os.readlink(path)))
        elif path.is_dir():
            entries.append((arcname + "/", None, 0o755, None))
        elif path.is_file():
            mode = 0o755 if os.access(path, os.X_OK) else 0o644
            entries.append((arcname, path.read_bytes(), mode, None))
    return entries


def build_tarball(stage_dir: Path, output_path: Path, version: str, epoch: int) -> None:
    top = f"gitrust-{version}-linux-x86_64"
    entries = collect_tar_entries(stage_dir, top)
    readme = (
        f"gitRUST {version} (Linux x86_64 portable archive)\n\n"
        "Run directly:\n"
        "  ./bin/gitrust\n\n"
        "Desktop integration files are under ./share/applications/, ./share/metainfo/,\n"
        "and ./share/icons/hicolor/. Complete license and third-party notices are under\n"
        "./share/licenses/gitrust/.\n"
    ).encode("utf-8")
    entries.append((f"{top}/README.txt", readme, 0o644, None))
    archive = build_deterministic_targz(entries, epoch)
    output_path.write_bytes(archive)


def ar_member(name: str, payload: bytes, epoch: int) -> bytes:
    header = (
        f"{name:<16}"
        f"{epoch:<12d}"
        f"{'0':<6}"
        f"{'0':<6}"
        f"{'100644':<8}"
        f"{len(payload):<10d}"
        "`\n"
    ).encode("ascii")
    if len(header) != 60:
        raise RuntimeError(f"Invalid ar header length {len(header)} for {name}")
    pad = b"\n" if len(payload) % 2 == 1 else b""
    return header + payload + pad


def build_deb(stage_dir: Path, output_path: Path, version: str, release: str, epoch: int) -> None:
    deb_version = f"{semver_to_tilde(version)}-{release}"

    # Build normalized data tree under ./usr/...
    data_entries: list[tuple[str, bytes | None, int, str | None]] = [
        ("./", None, 0o755, None),
        ("./usr/", None, 0o755, None),
        ("./usr/bin/", None, 0o755, None),
        ("./usr/share/", None, 0o755, None),
        ("./usr/share/doc/", None, 0o755, None),
        ("./usr/share/doc/gitrust/", None, 0o755, None),
    ]
    md5_lines: list[str] = []
    installed_bytes = 0

    for path in sorted(stage_dir.rglob("*")):
        rel = path.relative_to(stage_dir).as_posix()
        usr_rel = f"usr/{rel}"

        arcname = f"./{usr_rel}"
        if path.is_dir():
            data_entries.append((arcname + "/", None, 0o755, None))
        elif path.is_file():
            content = path.read_bytes()
            mode = 0o755 if os.access(path, os.X_OK) else 0o644
            data_entries.append((arcname, content, mode, None))
            installed_bytes += len(content)
            md5 = hashlib.md5(content).hexdigest()
            md5_lines.append(f"{md5}  {usr_rel}")

    copyright_text = (
        "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n"
        "Upstream-Name: gitRUST\n"
        "Source: https://github.com/enthonyaraujo/gitRUST\n\n"
        "Files: *\n"
        "Copyright: Enthony Araujo de Oliveira\n"
        "License: MIT\n"
        " Full project MIT license and all statically linked crate, font (Adobe OFL-1.1,\n"
        " epaint_default_fonts), ring (Apache-2.0 AND ISC), and Apache-2.0 redistribution\n"
        " notices are installed under /usr/share/licenses/gitrust/.\n"
    ).encode("utf-8")
    data_entries.append(("./usr/share/doc/gitrust/copyright", copyright_text, 0o644, None))
    installed_bytes += len(copyright_text)
    md5_lines.append(f"{hashlib.md5(copyright_text).hexdigest()}  usr/share/doc/gitrust/copyright")

    # Deduplicate directories before packing.
    seen_arcnames: set[str] = set()
    unique_data_entries = []
    for entry in sorted(data_entries, key=lambda item: item[0]):
        if entry[0] not in seen_arcnames:
            seen_arcnames.add(entry[0])
            unique_data_entries.append(entry)

    installed_kib = max(1, (installed_bytes + 1023) // 1024)
    control_text = (
        "Package: gitrust\n"
        f"Version: {deb_version}\n"
        "Section: vcs\n"
        "Priority: optional\n"
        "Architecture: amd64\n"
        f"Installed-Size: {installed_kib}\n"
        "Maintainer: Enthony Araujo de Oliveira <enthonyaraujo01@gmail.com>\n"
        "Homepage: https://github.com/enthonyaraujo/gitRUST\n"
        "Depends: libc6, git (>= 1:2.45.0)\n"
        "Recommends: libwayland-client0, libxkbcommon0, libvulkan1, xdg-desktop-portal\n"
        "Description: Native Rust desktop Git client\n"
        " gitRUST is an independent, free, and open-source native desktop Git client\n"
        " written in Rust with egui, eframe, and wgpu. It provides shell-free Git\n"
        " execution, untrusted-repository isolation, native OS credential storage,\n"
        " and zero telemetry.\n"
    ).encode("utf-8")
    md5_bytes = ("\n".join(sorted(md5_lines)) + "\n").encode("utf-8")
    postrm_script = (
        "#!/bin/sh\n"
        "set -eu\n"
        "\n"
        'if [ "${1:-}" != "purge" ]; then\n'
        "    exit 0\n"
        "fi\n"
        "\n"
        "safe_remove_gitrust_dir() {\n"
        '    target="$1"\n'
        '    [ -n "$target" ] || return 0\n'
        '    case "$target" in\n'
        "        /*..*|*'/../'*|*'/..') return 0 ;;\n"
        "        /*/gitrust)\n"
        '            if [ -d "$target" ] && [ ! -L "$target" ]; then\n'
        '                rm -rf -- "$target"\n'
        "            fi\n"
        "            ;;\n"
        "    esac\n"
        "}\n"
        "\n"
        "safe_remove_oauth_desktop() {\n"
        '    target="$1"\n'
        '    [ -n "$target" ] || return 0\n'
        '    case "$target" in\n'
        "        /*/applications/io.github.enthonyaraujo.gitRUST.OAuth.desktop)\n"
        '            if [ -f "$target" ] && [ ! -L "$target" ]; then\n'
        '                rm -f -- "$target"\n'
        "            fi\n"
        "            ;;\n"
        "    esac\n"
        "}\n"
        "\n"
        "purge_home() {\n"
        '    user="$1"\n'
        '    uid="$2"\n'
        '    home="$3"\n'
        '    [ -n "$home" ] && [ -d "$home" ] && [ ! -L "$home" ] || return 0\n'
        '    safe_remove_gitrust_dir "$home/.config/gitrust"\n'
        '    safe_remove_gitrust_dir "$home/.local/share/gitrust"\n'
        '    safe_remove_gitrust_dir "$home/.cache/gitrust"\n'
        '    safe_remove_oauth_desktop "$home/.local/share/applications/io.github.enthonyaraujo.gitRUST.OAuth.desktop"\n'
        '    safe_remove_gitrust_dir "/run/user/$uid/gitrust"\n'
        '    if [ -S "/run/user/$uid/bus" ] && command -v secret-tool >/dev/null 2>&1; then\n'
        '        if [ "$uid" -eq 0 ]; then\n'
        '            DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" secret-tool clear application gitRUST >/dev/null 2>&1 || true\n'
        "        elif command -v runuser >/dev/null 2>&1; then\n"
        '            runuser -u "$user" -- env DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus" secret-tool clear application gitRUST >/dev/null 2>&1 || true\n'
        "        fi\n"
        "    fi\n"
        "}\n"
        "\n"
        'purge_home root 0 /root\n'
        'if [ -r /etc/passwd ]; then\n'
        '    while IFS=: read -r user _ uid _ _ home _; do\n'
        '        case "$uid" in\n'
        "            ''|*[!0-9]*) continue ;;\n"
        "        esac\n"
        '        if [ "$uid" -ge 1000 ] && [ "$uid" -lt 65534 ]; then\n'
        '            purge_home "$user" "$uid" "$home"\n'
        "        fi\n"
        "    done < /etc/passwd\n"
        "fi\n"
        "\n"
        "exit 0\n"
    ).encode("utf-8")

    control_tar = build_deterministic_targz(
        [
            ("./", None, 0o755, None),
            ("./control", control_text, 0o644, None),
            ("./md5sums", md5_bytes, 0o644, None),
            ("./postrm", postrm_script, 0o755, None),
        ],
        epoch,
    )
    data_tar = build_deterministic_targz(unique_data_entries, epoch)

    deb_bytes = (
        b"!<arch>\n"
        + ar_member("debian-binary", b"2.0\n", epoch)
        + ar_member("control.tar.gz", control_tar, epoch)
        + ar_member("data.tar.gz", data_tar, epoch)
    )
    output_path.write_bytes(deb_bytes)


def build_rpm(
    workspace_root: Path,
    stage_dir: Path,
    output_dir: Path,
    version: str,
    release: str,
    epoch: int,
) -> Path:
    rpmbuild = shutil.which("rpmbuild")
    if not rpmbuild:
        raise RuntimeError("rpmbuild is required to build .rpm packages.")

    rpm_version = semver_to_tilde(version)
    spec_path = workspace_root / "packaging" / "linux" / "gitrust.spec"

    with tempfile.TemporaryDirectory(prefix="gitrust-rpmbuild-") as tmp:
        topdir = Path(tmp)
        for sub in ("BUILD", "BUILDROOT", "RPMS", "SOURCES", "SPECS", "SRPMS"):
            (topdir / sub).mkdir()

        env = os.environ.copy()
        env["SOURCE_DATE_EPOCH"] = str(epoch)
        env["LC_ALL"] = "C"
        env["TZ"] = "UTC"

        subprocess.run(
            [
                rpmbuild,
                "-bb",
                "--define",
                f"_topdir {topdir}",
                "--define",
                f"gitrust_rpm_version {rpm_version}",
                "--define",
                f"gitrust_rpm_release {release}",
                "--define",
                f"gitrust_stage_dir {stage_dir}",
                str(spec_path),
            ],
            check=True,
            env=env,
        )

        rpms = sorted((topdir / "RPMS").rglob("*.rpm"))
        if len(rpms) != 1:
            raise RuntimeError(f"Expected 1 RPM output, found {len(rpms)}")
        target_name = f"gitrust-{rpm_version}-{release}.x86_64.rpm"
        target_path = output_dir / target_name
        shutil.copyfile(rpms[0], target_path)
        return target_path


def populate_appdir(stage_dir: Path, appdir: Path, epoch: int) -> None:
    if appdir.exists():
        shutil.rmtree(appdir)
    shutil.copytree(stage_dir, appdir / "usr")

    # Direct symlink avoids any shell wrapper invocation inside AppImage.
    os.symlink("usr/bin/gitrust", appdir / "AppRun")
    shutil.copyfile(
        stage_dir / "share" / "applications" / "gitrust.desktop",
        appdir / "gitrust.desktop",
    )
    shutil.copyfile(
        stage_dir / "share" / "icons" / "hicolor" / "256x256" / "apps" / "gitrust.png",
        appdir / "gitrust.png",
    )
    shutil.copyfile(
        stage_dir / "share" / "icons" / "hicolor" / "scalable" / "apps" / "gitrust.svg",
        appdir / "gitrust.svg",
    )
    os.symlink("gitrust.png", appdir / ".DirIcon")
    normalize_tree_mtimes(appdir, epoch)


def build_appimage(
    stage_dir: Path,
    output_path: Path,
    runtime_path: Path,
    epoch: int,
) -> None:
    mksquashfs = shutil.which("mksquashfs")
    if not mksquashfs:
        raise RuntimeError("mksquashfs (squashfs-tools) is required to build .AppImage packages.")
    if not runtime_path.is_file() or runtime_path.stat().st_size == 0:
        raise RuntimeError(f"AppImage type-2 runtime not found or empty: {runtime_path}")

    with tempfile.TemporaryDirectory(prefix="gitrust-appimage-") as tmp:
        tmp_path = Path(tmp)
        appdir = tmp_path / "gitrust.AppDir"
        squash_path = tmp_path / "gitrust.squashfs"
        populate_appdir(stage_dir, appdir, epoch)

        mksquashfs_env = os.environ.copy()
        mksquashfs_env.pop("SOURCE_DATE_EPOCH", None)
        subprocess.run(
            [
                mksquashfs,
                str(appdir),
                str(squash_path),
                "-root-owned",
                "-noappend",
                "-no-xattrs",
                "-comp",
                "gzip",
                "-mkfs-time",
                str(epoch),
                "-all-time",
                str(epoch),
                "-processors",
                "1",
            ],
            check=True,
            env=mksquashfs_env,
        )

        with output_path.open("wb") as out:
            out.write(runtime_path.read_bytes())
            out.write(squash_path.read_bytes())
        output_path.chmod(0o755)


def write_sha256sums(output_dir: Path, artifacts: list[Path]) -> Path:
    lines = []
    for artifact in sorted(artifacts, key=lambda p: p.name):
        lines.append(f"{sha256_file(artifact)}  {artifact.name}")
    sums_path = output_dir / "SHA256SUMS"
    sums_path.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    return sums_path


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, default=Path.cwd(), help="Workspace root directory.")
    parser.add_argument(
        "--binary",
        type=Path,
        default=Path("target/release/gitrust"),
        help="Compiled release binary path.",
    )
    parser.add_argument("--output-dir", type=Path, required=True, help="Directory for built release artifacts.")
    parser.add_argument("--version", help="Version override (defaults to Cargo.toml workspace version).")
    parser.add_argument("--release", default="1", help="Package release revision (default: 1).")
    parser.add_argument("--target", default="x86_64-unknown-linux-gnu", help="Cargo target triple.")
    parser.add_argument(
        "--formats",
        nargs="+",
        choices=("tarball", "deb", "rpm", "appimage"),
        default=["tarball", "deb", "rpm"],
        help="Package formats to assemble.",
    )
    parser.add_argument(
        "--appimage-runtime",
        type=Path,
        help="Path to verified AppImage Type-2 x86_64 runtime binary (required when 'appimage' format is enabled).",
    )
    parser.add_argument(
        "--source-date-epoch",
        type=int,
        default=int(os.environ.get("SOURCE_DATE_EPOCH", str(DEFAULT_SOURCE_DATE_EPOCH))),
        help="Unix epoch timestamp for reproducible packaging.",
    )
    parser.add_argument(
        "--max-binary-bytes",
        type=int,
        default=MAX_BINARY_BYTES,
        help="Maximum permitted release executable size in bytes (default: 30,000,000).",
    )
    parser.add_argument(
        "--require-validators",
        action="store_true",
        help="Fail if desktop-file-validate or appstreamcli is unavailable.",
    )
    args = parser.parse_args()

    workspace_root = args.workspace.resolve()
    binary_path = args.binary.resolve()
    output_dir = args.output_dir.resolve()

    try:
        if not binary_path.is_file():
            raise RuntimeError(f"Release binary not found: {binary_path}")
        binary_size = binary_path.stat().st_size
        if binary_size > args.max_binary_bytes:
            raise RuntimeError(
                f"Release binary size {binary_size} bytes exceeds limit of {args.max_binary_bytes} bytes."
            )

        version = args.version or read_workspace_version(workspace_root)
        validate_desktop_and_appstream(workspace_root, args.require_validators)

        output_dir.mkdir(parents=True, exist_ok=True)
        artifacts: list[Path] = []

        with tempfile.TemporaryDirectory(prefix="gitrust-stage-") as tmp:
            tmp_path = Path(tmp)
            notices_dir = tmp_path / "notices"
            stage_dir = tmp_path / "stage"

            collect_all(workspace_root, notices_dir, args.target)
            populate_stage_tree(workspace_root, binary_path, notices_dir, stage_dir, args.source_date_epoch)

            sbom_path = output_dir / f"gitrust-{version}-linux-x86_64.spdx.json"
            sbom_doc = build_spdx_document(
                workspace_root,
                binary_path,
                version,
                args.target,
                args.source_date_epoch,
            )
            sbom_path.write_text(
                json.dumps(sbom_doc, indent=2, sort_keys=False) + "\n",
                encoding="utf-8",
                newline="\n",
            )
            artifacts.append(sbom_path)

            if "tarball" in args.formats:
                tarball_path = output_dir / f"gitrust-{version}-linux-x86_64.tar.gz"
                build_tarball(stage_dir, tarball_path, version, args.source_date_epoch)
                artifacts.append(tarball_path)

            if "deb" in args.formats:
                deb_ver = semver_to_tilde(version)
                deb_path = output_dir / f"gitrust_{deb_ver}-{args.release}_amd64.deb"
                build_deb(stage_dir, deb_path, version, args.release, args.source_date_epoch)
                artifacts.append(deb_path)

            if "rpm" in args.formats:
                rpm_path = build_rpm(
                    workspace_root,
                    stage_dir,
                    output_dir,
                    version,
                    args.release,
                    args.source_date_epoch,
                )
                artifacts.append(rpm_path)

            if "appimage" in args.formats:
                if not args.appimage_runtime:
                    raise RuntimeError("--appimage-runtime is required when building AppImage.")
                appimage_path = output_dir / f"gitrust-{version}-x86_64.AppImage"
                build_appimage(
                    stage_dir,
                    appimage_path,
                    args.appimage_runtime.resolve(),
                    args.source_date_epoch,
                )
                artifacts.append(appimage_path)

        sums_path = write_sha256sums(output_dir, artifacts)
        print(f"Release binary size: {binary_size:,} bytes (limit: {args.max_binary_bytes:,})")
        print(f"Generated {len(artifacts)} artifacts and {sums_path.name}:")
        print(sums_path.read_text(encoding="utf-8"), end="")
    except Exception as exc:  # noqa: BLE001
        print(f"error: {exc}", file=sys.stderr)
        return 1

    return 0


if __name__ == "__main__":
    sys.exit(main())
