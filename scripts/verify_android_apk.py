#!/usr/bin/env python3
"""Verify a Glance APK's package, version, ABI, SDK levels and signing certificate."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path


def fail(message: str) -> None:
    print(f"verify_android_apk: {message}", file=sys.stderr)
    raise SystemExit(1)


def run(command: list[str]) -> str:
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip()
        fail(f"{' '.join(command)} failed: {detail}")
    return result.stdout + result.stderr


def parse_badging(text: str) -> dict[str, object]:
    package_match = re.search(
        r"^package: name='([^']+)' versionCode='([^']+)' versionName='([^']*)'",
        text,
        re.MULTILINE,
    )
    if not package_match:
        fail("aapt2 badging is missing the package line")
    min_match = re.search(r"^(?:minSdkVersion|sdkVersion):'([^']+)'", text, re.MULTILINE)
    target_match = re.search(r"^targetSdkVersion:'([^']+)'", text, re.MULTILINE)
    if not min_match or not target_match:
        fail("aapt2 badging is missing sdkVersion or targetSdkVersion")
    native_match = re.search(r"^native-code:(.*)$", text, re.MULTILINE)
    native_abis: list[str] = []
    if native_match:
        native_abis = re.findall(r"'([^']+)'", native_match.group(1))
    permissions = sorted(set(re.findall(r"^uses-permission: name='([^']+)'", text, re.MULTILINE)))
    return {
        "package": package_match.group(1),
        "version_code": package_match.group(2),
        "version_name": package_match.group(3),
        "min_sdk": int(min_match.group(1)),
        "target_sdk": int(target_match.group(1)),
        "native_abis": native_abis,
        "debuggable": "application-debuggable" in text,
        "permissions": permissions,
    }


def parse_signer(text: str) -> tuple[str, str]:
    digest_match = re.search(
        r"Signer #1 certificate SHA-256 digest:\s*([0-9a-fA-F:]+)", text
    )
    subject_match = re.search(r"Signer #1 certificate DN:\s*(.+)", text)
    if not digest_match or not subject_match:
        fail("apksigner output is missing the signing certificate")
    digest = digest_match.group(1).replace(":", "").lower()
    if len(digest) != 64 or any(c not in "0123456789abcdef" for c in digest):
        fail("apksigner returned a malformed SHA-256 digest")
    return digest, subject_match.group(1).strip()


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apk", required=True, type=Path)
    parser.add_argument("--aapt2", required=True)
    parser.add_argument("--apksigner", required=True)
    parser.add_argument("--package", default="dev.duhbinci.glance")
    parser.add_argument("--abi", required=True)
    parser.add_argument("--version")
    parser.add_argument("--min-sdk", type=int, default=24)
    parser.add_argument("--target-sdk", type=int, default=36)
    parser.add_argument("--permission", action="append", default=[])
    parser.add_argument("--expected-signer")
    parser.add_argument("--allow-debug", action="store_true")
    args = parser.parse_args()

    if not args.apk.is_file():
        fail(f"APK does not exist: {args.apk}")

    badging = run([args.aapt2, "dump", "badging", str(args.apk)])
    info = parse_badging(badging)
    if info["package"] != args.package:
        fail(f"unexpected package: {info['package']}")
    if args.version is not None and info["version_name"] != args.version:
        fail(f"version mismatch: APK is {info['version_name']}, expected {args.version}")
    if info["min_sdk"] != args.min_sdk:
        fail(f"min SDK mismatch: APK is {info['min_sdk']}, expected {args.min_sdk}")
    if info["target_sdk"] != args.target_sdk:
        fail(f"target SDK mismatch: APK is {info['target_sdk']}, expected {args.target_sdk}")
    abis = info["native_abis"]
    if not isinstance(abis, list) or abis != [args.abi]:
        fail(f"native-code mismatch: APK has {abis}, expected only {args.abi}")
    if info["debuggable"] and not args.allow_debug:
        fail("APK is debuggable; release builds must set debuggable = false")
    permissions = set(info["permissions"]) if isinstance(info["permissions"], list) else set()
    for permission in args.permission:
        if permission not in permissions:
            fail(f"APK is missing required permission {permission}")

    signer_output = run(
        [args.apksigner, "verify", "--verbose", "--print-certs", str(args.apk)]
    )
    signer_sha256, signer_subject = parse_signer(signer_output)
    if not args.allow_debug and "Android Debug" in signer_subject:
        fail("APK is signed with the Android debug key")
    if args.expected_signer:
        expected = args.expected_signer.replace(":", "").lower()
        if signer_sha256 != expected:
            fail(
                f"signing certificate mismatch: APK is {signer_sha256}, expected {expected}"
            )

    result = {
        "apk": str(args.apk),
        "package": info["package"],
        "version_name": info["version_name"],
        "version_code": info["version_code"],
        "min_sdk": info["min_sdk"],
        "target_sdk": info["target_sdk"],
        "abi": args.abi,
        "debuggable": info["debuggable"],
        "sha256": sha256_file(args.apk),
        "size": args.apk.stat().st_size,
        "signer_sha256": signer_sha256,
        "signer_subject": signer_subject,
    }
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
