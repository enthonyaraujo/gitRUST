#!/usr/bin/env python3
"""Collect and verify complete third-party license notices for gitRUST binary distributions."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys


LICENSE_ELECTIONS = {
    "self_cell": "Apache-2.0",
    "r-efi": "MIT",
}

REQUIRED_EPAINT_FONT_NOTICES = (
    "fonts/Hack-Regular.txt",
    "fonts/OFL.txt",
    "fonts/UFL.txt",
    "fonts/egui-icons.txt",
    "fonts/emoji-icon-font-mit-license.txt",
)

REQUIRED_RING_NOTICES = (
    "LICENSE",
    "LICENSE-BoringSSL",
    "LICENSE-other-bits",
    "third_party/fiat/LICENSE",
)


def resolve_binary_packages(workspace_root: Path, target: str) -> list[dict]:
    """Return sorted third-party packages reachable from gitrust-app (normal/build deps)."""
    cmd = [
        "cargo",
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        target,
    ]
    raw = subprocess.check_output(cmd, cwd=workspace_root, text=True)
    metadata = json.loads(raw)

    packages_by_id = {pkg["id"]: pkg for pkg in metadata["packages"]}
    workspace_members = set(metadata["workspace_members"])
    nodes_by_id = {node["id"]: node for node in metadata["resolve"]["nodes"]}

    app_ids = [
        pkg_id
        for pkg_id in workspace_members
        if packages_by_id[pkg_id]["name"] == "gitrust-app"
    ]
    if len(app_ids) != 1:
        raise RuntimeError(f"Expected one gitrust-app workspace member, found {len(app_ids)}.")

    visited: set[str] = set()
    stack = [app_ids[0]]
    while stack:
        current = stack.pop()
        if current in visited:
            continue
        visited.add(current)
        node = nodes_by_id.get(current)
        if not node:
            continue
        for dep in node.get("deps", []):
            dep_kinds = dep.get("dep_kinds", [])
            # Keep normal and build dependencies; skip dev-only dependencies not linked into release binary.
            if not dep_kinds or any(kind.get("kind") != "dev" for kind in dep_kinds):
                stack.append(dep["pkg"])

    third_party = [
        packages_by_id[pkg_id]
        for pkg_id in visited
        if pkg_id not in workspace_members
    ]
    third_party.sort(key=lambda pkg: (pkg["name"].lower(), pkg["name"], pkg["version"]))
    return third_party


def copy_required_file(src: Path, dst: Path) -> None:
    if not src.is_file() or src.stat().st_size == 0:
        raise RuntimeError(f"Required license file is missing or empty: {src}")
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dst)


def find_apache_license(packages: list[dict]) -> Path:
    for pkg in packages:
        root = Path(pkg["manifest_path"]).parent
        for candidate in ("LICENSE-APACHE", "LICENSE-APACHE.txt", "LICENSE-APACHE.md"):
            path = root / candidate
            if path.is_file():
                text = path.read_text(encoding="utf-8", errors="replace")
                if "Apache License" in text and "Version 2.0" in text:
                    return path
    raise RuntimeError("Could not locate canonical Apache-2.0 license text in resolved Cargo crates.")


def collect_crate_notices(packages: list[dict]) -> list[tuple[str, str, str]]:
    """Collect non-empty upstream NOTICE files from resolved crates."""
    notices: list[tuple[str, str, str]] = []
    seen_texts: set[tuple[str, str]] = set()
    for pkg in packages:
        root = Path(pkg["manifest_path"]).parent
        for entry in sorted(root.iterdir()):
            if not entry.is_file():
                continue
            upper = entry.name.upper()
            if upper == "NOTICE" or upper.startswith("NOTICE.") or upper.startswith("NOTICE-"):
                content = entry.read_text(encoding="utf-8", errors="replace").strip()
                if content:
                    key = (pkg["name"], content)
                    if key not in seen_texts:
                        seen_texts.add(key)
                        notices.append((pkg["name"], pkg["version"], content))
    return notices


def collect_all(workspace_root: Path, output_dir: Path, target: str) -> dict:
    packages = resolve_binary_packages(workspace_root, target)
    if output_dir.exists():
        shutil.rmtree(output_dir)
    output_dir.mkdir(parents=True, exist_ok=True)

    # 1. Project MIT license and third-party notices summary.
    copy_required_file(workspace_root / "LICENSE", output_dir / "LICENSE")
    copy_required_file(
        workspace_root / "THIRD_PARTY_NOTICES.md",
        output_dir / "THIRD_PARTY_NOTICES.md",
    )

    # 2. Bundled Adobe OFL-1.1 font licenses.
    ui_assets = workspace_root / "crates" / "gitrust-ui" / "assets"
    copy_required_file(
        ui_assets / "SourceSans3-LICENSE.md",
        output_dir / "fonts" / "SourceSans3-LICENSE.md",
    )
    copy_required_file(
        ui_assets / "SourceCodePro-LICENSE.md",
        output_dir / "fonts" / "SourceCodePro-LICENSE.md",
    )

    # 3. Embedded epaint_default_fonts notices.
    epaint_pkgs = [p for p in packages if p["name"] == "epaint_default_fonts"]
    if not epaint_pkgs:
        raise RuntimeError("epaint_default_fonts was not found in resolved dependency graph.")
    epaint_root = Path(epaint_pkgs[0]["manifest_path"]).parent
    for rel in REQUIRED_EPAINT_FONT_NOTICES:
        copy_required_file(
            epaint_root / rel,
            output_dir / "fonts" / "epaint_default_fonts" / Path(rel).name,
        )

    # 4. ring (Apache-2.0 AND ISC + BoringSSL / Fiat notices).
    ring_pkgs = [p for p in packages if p["name"] == "ring"]
    if not ring_pkgs:
        raise RuntimeError("ring was not found in resolved dependency graph.")
    ring_root = Path(ring_pkgs[0]["manifest_path"]).parent
    for rel in REQUIRED_RING_NOTICES:
        dest_name = rel.replace("/", "-")
        copy_required_file(ring_root / rel, output_dir / "ring" / dest_name)

    # 5. Canonical Apache-2.0 license text.
    apache_src = find_apache_license(packages)
    copy_required_file(apache_src, output_dir / "licenses" / "APACHE-2.0.txt")

    # 6. Complete sorted third-party crate inventory + upstream NOTICE texts.
    lines = [
        "gitRUST — Third-Party Rust Crates Included in Binary Distribution",
        f"Target platform: {target}",
        f"Total resolved third-party crates: {len(packages)}",
        "",
        "Format: <crate> <version> | <declared license> [| elected: <license>] | <repository>",
        "=" * 80,
    ]
    for pkg in packages:
        name = pkg["name"]
        version = pkg["version"]
        declared = pkg.get("license") or "SEE-PACKAGE"
        elected = LICENSE_ELECTIONS.get(name)
        repo = pkg.get("repository") or pkg.get("homepage") or "-"
        if elected:
            lines.append(f"{name} {version} | {declared} | elected: {elected} | {repo}")
        else:
            lines.append(f"{name} {version} | {declared} | {repo}")

    notices = collect_crate_notices(packages)
    if notices:
        lines.extend(["", "Upstream NOTICE Files", "=" * 80])
        for name, version, content in notices:
            lines.extend(["", f"--- {name} {version} ---", content])

    (output_dir / "THIRD_PARTY_CRATES.txt").write_text(
        "\n".join(lines) + "\n", encoding="utf-8", newline="\n"
    )

    # Final verification of required files.
    required_outputs = [
        output_dir / "LICENSE",
        output_dir / "THIRD_PARTY_NOTICES.md",
        output_dir / "THIRD_PARTY_CRATES.txt",
        output_dir / "licenses" / "APACHE-2.0.txt",
        output_dir / "fonts" / "SourceSans3-LICENSE.md",
        output_dir / "fonts" / "SourceCodePro-LICENSE.md",
        output_dir / "fonts" / "epaint_default_fonts" / "Hack-Regular.txt",
        output_dir / "fonts" / "epaint_default_fonts" / "OFL.txt",
        output_dir / "fonts" / "epaint_default_fonts" / "UFL.txt",
        output_dir / "fonts" / "epaint_default_fonts" / "emoji-icon-font-mit-license.txt",
        output_dir / "ring" / "LICENSE",
        output_dir / "ring" / "LICENSE-BoringSSL",
    ]
    for required in required_outputs:
        if not required.is_file() or required.stat().st_size == 0:
            raise RuntimeError(f"Verification failed: missing bundled notice {required}")

    return {
        "target": target,
        "third_party_crates": len(packages),
        "upstream_notices": len(notices),
        "bundled_files": sorted(
            str(p.relative_to(output_dir)) for p in output_dir.rglob("*") if p.is_file()
        ),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, default=Path.cwd(), help="Workspace root directory.")
    parser.add_argument("--output", type=Path, required=True, help="Directory to populate with license notices.")
    parser.add_argument("--target", default="x86_64-unknown-linux-gnu", help="Cargo target triple.")
    args = parser.parse_args()

    try:
        summary = collect_all(args.workspace.resolve(), args.output.resolve(), args.target)
    except Exception as exc:  # noqa: BLE001
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(json.dumps(summary, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
