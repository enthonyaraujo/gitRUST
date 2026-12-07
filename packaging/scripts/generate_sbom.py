#!/usr/bin/env python3
"""Generate a deterministic SPDX 2.3 JSON SBOM for a gitRUST release binary."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import sys

from collect_notices import LICENSE_ELECTIONS, resolve_binary_packages


def spdx_id_fragment(value: str) -> str:
    return re.sub(r"[^A-Za-z0-9.-]", "-", value)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def build_spdx_document(
    workspace_root: Path,
    binary_path: Path,
    version: str,
    target: str,
    source_date_epoch: int,
) -> dict:
    packages = resolve_binary_packages(workspace_root, target)
    binary_sha256 = sha256_file(binary_path)
    created = datetime.fromtimestamp(source_date_epoch, tz=timezone.utc).strftime(
        "%Y-%m-%dT%H:%M:%SZ"
    )

    root_pkg_id = "SPDXRef-Package-gitrust"
    binary_file_id = "SPDXRef-File-gitrust-binary"
    namespace = (
        f"https://github.com/enthonyaraujo/gitRUST/spdx/"
        f"gitrust-{version}-{target}-{binary_sha256[:16]}"
    )

    spdx_packages = [
        {
            "SPDXID": root_pkg_id,
            "name": "gitRUST",
            "versionInfo": version,
            "downloadLocation": "https://github.com/enthonyaraujo/gitRUST",
            "filesAnalyzed": False,
            "licenseConcluded": "MIT",
            "licenseDeclared": "MIT",
            "copyrightText": "Copyright (c) Enthony Araujo de Oliveira",
            "supplier": "Person: Enthony Araujo de Oliveira",
            "externalRefs": [
                {
                    "referenceCategory": "PACKAGE-MANAGER",
                    "referenceType": "purl",
                    "referenceLocator": f"pkg:cargo/gitrust-app@{version}",
                }
            ],
        }
    ]

    relationships = [
        {
            "spdxElementId": "SPDXRef-DOCUMENT",
            "relationshipType": "DESCRIBES",
            "relatedSpdxElement": root_pkg_id,
        },
        {
            "spdxElementId": root_pkg_id,
            "relationshipType": "CONTAINS",
            "relatedSpdxElement": binary_file_id,
        },
    ]

    seen_ids: set[str] = {root_pkg_id}
    for pkg in packages:
        name = pkg["name"]
        pkg_version = pkg["version"]
        declared = pkg.get("license") or "NOASSERTION"
        concluded = LICENSE_ELECTIONS.get(name, declared)
        base_id = f"SPDXRef-Package-cargo-{spdx_id_fragment(name)}-{spdx_id_fragment(pkg_version)}"
        spdx_id = base_id
        suffix = 2
        while spdx_id in seen_ids:
            spdx_id = f"{base_id}-{suffix}"
            suffix += 1
        seen_ids.add(spdx_id)

        download = pkg.get("repository") or pkg.get("homepage") or "NOASSERTION"
        spdx_packages.append(
            {
                "SPDXID": spdx_id,
                "name": name,
                "versionInfo": pkg_version,
                "downloadLocation": download,
                "filesAnalyzed": False,
                "licenseConcluded": concluded,
                "licenseDeclared": declared,
                "copyrightText": "NOASSERTION",
                "externalRefs": [
                    {
                        "referenceCategory": "PACKAGE-MANAGER",
                        "referenceType": "purl",
                        "referenceLocator": f"pkg:cargo/{name}@{pkg_version}",
                    }
                ],
            }
        )
        relationships.append(
            {
                "spdxElementId": root_pkg_id,
                "relationshipType": "DEPENDS_ON",
                "relatedSpdxElement": spdx_id,
            }
        )

    return {
        "spdxVersion": "SPDX-2.3",
        "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT",
        "name": f"gitrust-{version}-{target}",
        "documentNamespace": namespace,
        "creationInfo": {
            "created": created,
            "creators": [
                "Tool: gitrust-generate-sbom-1.0",
                "Organization: gitRUST",
            ],
            "licenseListVersion": "3.25",
        },
        "files": [
            {
                "SPDXID": binary_file_id,
                "fileName": f"./bin/{binary_path.name}",
                "checksums": [
                    {
                        "algorithm": "SHA256",
                        "checksumValue": binary_sha256,
                    }
                ],
                "licenseConcluded": "MIT",
                "copyrightText": "Copyright (c) Enthony Araujo de Oliveira",
            }
        ],
        "packages": spdx_packages,
        "relationships": relationships,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workspace", type=Path, default=Path.cwd(), help="Workspace root directory.")
    parser.add_argument("--binary", type=Path, required=True, help="Compiled gitrust release binary.")
    parser.add_argument("--version", required=True, help="Package version string.")
    parser.add_argument("--target", default="x86_64-unknown-linux-gnu", help="Cargo target triple.")
    parser.add_argument("--output", type=Path, required=True, help="Output SPDX JSON file path.")
    parser.add_argument(
        "--source-date-epoch",
        type=int,
        default=int(os.environ.get("SOURCE_DATE_EPOCH", "1796601600")),
        help="Unix timestamp for deterministic SPDX creationInfo.created.",
    )
    args = parser.parse_args()

    try:
        doc = build_spdx_document(
            args.workspace.resolve(),
            args.binary.resolve(),
            args.version,
            args.target,
            args.source_date_epoch,
        )
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(
            json.dumps(doc, indent=2, sort_keys=False) + "\n",
            encoding="utf-8",
            newline="\n",
        )
    except Exception as exc:  # noqa: BLE001
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(f"Wrote SPDX SBOM with {len(doc['packages'])} packages to {args.output}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
