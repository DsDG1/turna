#!/usr/bin/env python3
"""Build a Shorebird patch on a private mirror track and upload it to a self-hosted server.

The build runs against Shorebird Cloud (SHOREBIRD_HOSTED_URL, default official cloud)
on a throwaway track ``ci-build-<utc>-<rand>`` so production tracks on Shorebird Cloud
are never modified. The script queries Shorebird's patch check endpoint for that mirror
track, downloads the raw zstd diff, verifies its RSA signature against the configured
public key, and PUTs the diff plus metadata headers to ``--upload-url``.

Signing/verification:
  - Requires ``--public-key-path`` (PEM or DER, PKCS#1 or SPKI RSA public key) and one of
    ``--private-key-path`` or ``--sign-cmd`` for Shorebird patch signing.
  - Upload token is read ONLY from env ``PATCH_UPLOAD_TOKEN`` (never a CLI flag).

Usage:
    PATCH_UPLOAD_TOKEN=... python tool/publish_shorebird_patch.py \
        --platform android --track stable --release-version 0.9.1 \
        --upload-url https://example.com/admin/api/v1/code-patches \
        --public-key-path patch_sign.pub --private-key-path patch_sign.pem
"""

from __future__ import annotations

import argparse
import base64
import binascii
import hashlib
import hmac
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import uuid
from datetime import UTC, datetime
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_HOSTED_URL = "https://api.shorebird.dev"
MAX_DIFF_BYTES = 80 * 1024 * 1024
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"
SHA256_DIGEST_INFO = bytes.fromhex("3031300d060960864801650304020105000420")
HEX_64_RE = re.compile(r"^[0-9a-f]{64}$")
SAFE_PLATFORM_ARCH_RE = re.compile(r"^[A-Za-z0-9_.-]{1,32}$")


class PublishPatchError(Exception):
    """The patch could not be built, verified, downloaded, or uploaded."""


def _read_tlv(data: bytes, offset: int) -> tuple[int, bytes, int]:
    if offset >= len(data):
        raise PublishPatchError("Truncated DER structure")
    tag = data[offset]
    pos = offset + 1
    if pos >= len(data):
        raise PublishPatchError("Missing DER length byte")
    first_len = data[pos]
    pos += 1
    if first_len & 0x80:
        count = first_len & 0x7F
        if count == 0 or count > 4 or pos + count > len(data):
            raise PublishPatchError("Invalid DER length encoding")
        length = int.from_bytes(data[pos : pos + count], "big")
        pos += count
    else:
        length = first_len
    end = pos + length
    if end > len(data):
        raise PublishPatchError("DER value extends past buffer")
    return tag, data[pos:end], end


def _pem_to_der(data: bytes) -> bytes:
    if b"-----BEGIN" not in data:
        return data
    lines = data.decode("ascii", errors="strict").splitlines()
    collecting = False
    chunks: list[str] = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("-----BEGIN "):
            collecting = True
            continue
        if stripped.startswith("-----END "):
            break
        if collecting and stripped:
            chunks.append(stripped)
    if not chunks:
        raise PublishPatchError("Empty PEM block")
    try:
        return base64.b64decode("".join(chunks), validate=True)
    except binascii.Error as exc:
        raise PublishPatchError("Invalid base64 in PEM public key") from exc


def parse_rsa_public_key(raw: bytes) -> tuple[int, int, bytes]:
    """Return (modulus, exponent, canonical PKCS#1 RSAPublicKey DER)."""
    der = _pem_to_der(raw)
    tag, seq_body, seq_end = _read_tlv(der, 0)
    if tag != 0x30:
        raise PublishPatchError("RSA public key must be a DER SEQUENCE")
    first_tag, _first_body, after_first = _read_tlv(seq_body, 0)
    if first_tag == 0x30:
        bit_string_tag, bit_string_body, _ = _read_tlv(seq_body, after_first)
        if bit_string_tag != 0x03 or not bit_string_body or bit_string_body[0] != 0:
            raise PublishPatchError("Invalid SPKI BIT STRING")
        key_der = bit_string_body[1:]
        key_tag, key_body, key_end = _read_tlv(key_der, 0)
        if key_tag != 0x30 or key_end != len(key_der):
            raise PublishPatchError("Invalid RSAPublicKey inside SPKI")
        canonical_der = key_der
        body = key_body
    elif first_tag == 0x02:
        canonical_der = der[:seq_end]
        body = seq_body
    else:
        raise PublishPatchError("Unrecognized RSA public key format")

    mod_tag, mod_bytes, next_pos = _read_tlv(body, 0)
    exp_tag, exp_bytes, exp_end = _read_tlv(body, next_pos)
    if mod_tag != 0x02 or exp_tag != 0x02 or exp_end > len(body):
        raise PublishPatchError("RSAPublicKey must contain modulus and exponent INTEGERs")
    if mod_bytes.startswith(b"\x00"):
        mod_bytes = mod_bytes[1:]
    n = int.from_bytes(mod_bytes, "big")
    e = int.from_bytes(exp_bytes, "big")
    if n.bit_length() < 1024 or e < 3 or e % 2 == 0:
        raise PublishPatchError("RSA modulus or exponent is out of range")
    return n, e, canonical_der


def verify_rsa_sha256_pkcs1(signature_b64: str, message_ascii: bytes, n: int, e: int) -> bool:
    """Strict RSASSA-PKCS1-v1_5 SHA-256 verification of signature over message_ascii."""
    try:
        sig = base64.b64decode(signature_b64, validate=True)
    except (binascii.Error, ValueError):
        return False
    k = (n.bit_length() + 7) // 8
    if len(sig) != k:
        return False
    s = int.from_bytes(sig, "big")
    if s >= n:
        return False
    em = pow(s, e, n).to_bytes(k, "big")
    digest_info = SHA256_DIGEST_INFO + hashlib.sha256(message_ascii).digest()
    ps_len = k - len(digest_info) - 3
    if ps_len < 8:
        return False
    expected = b"\x00\x01" + b"\xff" * ps_len + b"\x00" + digest_info
    return hmac.compare_digest(em, expected)


def _require_secure_url(url: str, label: str) -> str:
    parts = urllib.parse.urlsplit(url)
    if parts.scheme == "https" and parts.hostname:
        return url
    if parts.scheme == "http" and parts.hostname in {"127.0.0.1", "localhost"}:
        return url
    raise PublishPatchError(f"{label} must use HTTPS (loopback HTTP allowed for tests)")


def read_app_id(yaml_path: Path) -> str:
    if not yaml_path.is_file():
        raise PublishPatchError(f"shorebird.yaml not found at {yaml_path}")
    for line in yaml_path.read_text(encoding="utf-8").splitlines():
        content = line.split("#", 1)[0].strip()
        if content.startswith("app_id:"):
            value = content.split(":", 1)[1].strip().strip("'\"").strip()
            if value:
                return value
    raise PublishPatchError("app_id missing from shorebird.yaml; pass --app-id")


def build_patch_command(args: argparse.Namespace, mirror_track: str) -> list[str]:
    cmd = [
        args.shorebird_bin,
        "patch",
        args.platform,
        "--track",
        mirror_track,
        "--release-version",
        args.release_version,
        "--public-key-path",
        args.public_key_path,
    ]
    if args.private_key_path:
        cmd.extend(["--private-key-path", args.private_key_path])
    elif args.sign_cmd:
        cmd.extend(["--sign-cmd", args.sign_cmd])
    cmd.append("--no-confirm")
    return cmd


def run_patch_build(cmd: list[str], hosted_url: str) -> None:
    env = dict(os.environ, SHOREBIRD_HOSTED_URL=hosted_url)
    completed = subprocess.run(cmd, env=env, check=False)
    if completed.returncode != 0:
        raise PublishPatchError(f"shorebird patch exited with status {completed.returncode}")


def http_post_json(url: str, payload: dict[str, Any], timeout: float = 60.0) -> dict[str, Any]:
    _require_secure_url(url, "Check URL")
    body = json.dumps(payload).encode("utf-8")
    request = urllib.request.Request(
        url,
        data=body,
        headers={"Content-Type": "application/json", "Accept": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:
        raw = response.read()
    value = json.loads(raw.decode("utf-8"))
    if not isinstance(value, dict):
        raise PublishPatchError("Patch check response is not a JSON object")
    return value


def fetch_official_patch(
    check_url: str,
    *,
    app_id: str,
    release_version: str,
    platform: str,
    arch: str,
    channel: str,
    client_id: str,
) -> dict[str, Any]:
    body = {
        "app_id": app_id,
        "release_version": release_version,
        "platform": platform,
        "arch": arch,
        "channel": channel,
        "client_id": client_id,
    }
    response = http_post_json(check_url, body)
    if response.get("patch_available") is not True or not isinstance(response.get("patch"), dict):
        raise PublishPatchError("Mirror track did not report an available patch")
    patch: dict[str, Any] = response["patch"]
    return patch


def download_diff(url: str, dest: Path, max_bytes: int = MAX_DIFF_BYTES) -> None:
    _require_secure_url(url, "Patch download_url")
    total = 0
    with (
        urllib.request.urlopen(url, timeout=120) as response,
        dest.open("wb") as out,
    ):
        while True:
            chunk = response.read(1024 * 1024)
            if not chunk:
                break
            total += len(chunk)
            if total > max_bytes:
                raise PublishPatchError("Downloaded patch exceeds size limit")
            out.write(chunk)
    if total <= 4:
        raise PublishPatchError("Downloaded patch is too small")
    with dest.open("rb") as check:
        magic = check.read(4)
    if magic != ZSTD_MAGIC:
        raise PublishPatchError("Downloaded patch is not a zstd payload")


def upload_patch(
    upload_url: str,
    diff_path: Path,
    *,
    fields: dict[str, str],
    token: str,
) -> None:
    _require_secure_url(upload_url, "Upload URL")
    if not token:
        raise PublishPatchError("PATCH_UPLOAD_TOKEN environment variable is required")
    headers = {
        "Authorization": f"Bearer {token}",
        "Content-Type": "application/octet-stream",
        "Idempotency-Key": str(uuid.uuid4()),
        "X-Patch-App-Id": fields["app_id"],
        "X-Patch-Release-Version": fields["release_version"],
        "X-Patch-Platform": fields["platform"],
        "X-Patch-Arch": fields["arch"],
        "X-Patch-Number": str(fields["number"]),
        "X-Patch-Target-Hash": fields["hash"],
        "X-Patch-Hash-Signature": fields["hash_signature"],
        "X-Patch-Key-Id": fields["key_id"],
    }
    request = urllib.request.Request(
        upload_url,
        data=diff_path.read_bytes(),
        headers=headers,
        method="PUT",
    )
    try:
        with urllib.request.urlopen(request, timeout=300) as response:
            status = response.status
            response.read()
    except urllib.error.HTTPError as exc:
        detail = exc.read(512).decode("utf-8", errors="replace")
        raise PublishPatchError(f"Upload failed HTTP {exc.code}: {detail}") from exc
    if not (200 <= status < 300):
        raise PublishPatchError(f"Upload failed with HTTP status {status}")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", required=True, choices=["android", "ios"])
    parser.add_argument("--arch", default="aarch64")
    parser.add_argument(
        "--track", required=True, help="Logical rollout track label (metadata only)"
    )
    parser.add_argument(
        "--upload-url", required=True, help="HTTPS URL of the admin code-patches endpoint"
    )
    parser.add_argument("--app-id", default=None)
    parser.add_argument("--shorebird-yaml", default=str(ROOT / "shorebird.yaml"))
    parser.add_argument(
        "--release-version", required=True, help="Baseline release version, e.g. 0.9.1"
    )
    parser.add_argument("--public-key-path", required=True, help="RSA public key (PEM or DER)")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--private-key-path", default=None)
    group.add_argument("--sign-cmd", default=None)
    parser.add_argument("--key-id", default=None)
    parser.add_argument("--shorebird-bin", default="shorebird")
    parser.add_argument("--hosted-url", default=DEFAULT_HOSTED_URL)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args(argv)
    if not SAFE_PLATFORM_ARCH_RE.match(args.arch):
        parser.error("--arch contains unsafe characters")
    if not args.release_version or any(c.isspace() or ord(c) < 32 for c in args.release_version):
        parser.error("--release-version must be non-empty without whitespace")
    return args


def execute(args: argparse.Namespace) -> dict[str, Any]:
    app_id = args.app_id or read_app_id(Path(args.shorebird_yaml))
    hosted_url = args.hosted_url.rstrip("/")
    stamp = datetime.now(UTC).strftime("%Y%m%d%H%M%S")
    mirror_track = f"ci-build-{stamp}-{secrets.token_hex(3)}"
    cmd = build_patch_command(args, mirror_track)
    check_url = f"{hosted_url}/api/v1/patches/check"

    if args.dry_run:
        return {
            "dry_run": True,
            "app_id": app_id,
            "mirror_track": mirror_track,
            "logical_track": args.track,
            "command": cmd,
            "check_url": check_url,
            "upload_url": args.upload_url,
        }

    n, e, canonical_der = parse_rsa_public_key(Path(args.public_key_path).read_bytes())
    key_id = args.key_id or hashlib.sha256(canonical_der).hexdigest()[:16]
    run_patch_build(cmd, hosted_url)
    client_id = str(uuid.uuid4())
    patch = fetch_official_patch(
        check_url,
        app_id=app_id,
        release_version=args.release_version,
        platform=args.platform,
        arch=args.arch,
        channel=mirror_track,
        client_id=client_id,
    )
    number = patch.get("number")
    target_hash = patch.get("hash")
    signature = patch.get("hash_signature")
    download_url = patch.get("download_url")
    if type(number) is not int or number < 1:
        raise PublishPatchError("Patch response has invalid number")
    if not isinstance(target_hash, str) or not HEX_64_RE.match(target_hash):
        raise PublishPatchError("Patch response has invalid hash")
    if not isinstance(signature, str) or not signature:
        raise PublishPatchError("Patch response is missing hash_signature")
    if not isinstance(download_url, str):
        raise PublishPatchError("Patch response is missing download_url")
    if not verify_rsa_sha256_pkcs1(signature, target_hash.encode("ascii"), n, e):
        raise PublishPatchError("Patch hash_signature does not verify against --public-key-path")

    with tempfile.TemporaryDirectory(prefix="turna-sb-patch-") as tmpdir:
        diff_path = Path(tmpdir) / f"{target_hash}.patch"
        download_diff(download_url, diff_path)
        upload_patch(
            args.upload_url,
            diff_path,
            fields={
                "app_id": app_id,
                "release_version": args.release_version,
                "platform": args.platform,
                "arch": args.arch,
                "number": str(number),
                "hash": target_hash,
                "hash_signature": signature,
                "key_id": key_id,
            },
            token=os.environ.get("PATCH_UPLOAD_TOKEN", ""),
        )
    return {
        "uploaded": True,
        "patch_number": number,
        "target_hash": target_hash,
        "key_id": key_id,
        "logical_track": args.track,
    }


def main(argv: list[str] | None = None) -> int:
    try:
        result = execute(parse_args(argv))
    except (PublishPatchError, OSError, urllib.error.URLError, json.JSONDecodeError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1
    print(json.dumps(result, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
