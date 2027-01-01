"""Sign an already-built app in a temporary GitHub macOS runner keychain."""
import base64
import os
from pathlib import Path
import secrets
import shlex
import subprocess
import tempfile


def secret(name):
    value = os.environ.pop(name, "").strip()
    if not value:
        raise SystemExit(f"Missing release secret {name}")
    return value


def security(*args):
    result = subprocess.run(["security", *args], capture_output=True, text=True)
    if result.returncode:
        raise SystemExit(f"Keychain operation failed: {args[0]}")
    return result.stdout


if os.environ.get("GITHUB_ACTIONS") != "true":
    raise SystemExit("Run on a disposable Actions runner")
os.umask(0o077)
cert = base64.b64decode(secret("MACOS_CERTIFICATE_P12_BASE64"), validate=True)
password = secret("MACOS_CERTIFICATE_PASSWORD")
key = secret("APPLE_NOTARY_KEY_P8")
key_id = secret("APPLE_NOTARY_KEY_ID")
issuer = secret("APPLE_NOTARY_ISSUER_ID")
ed = secret("SPARKLE_PRIVATE_KEY")
original = shlex.split(security("list-keychains", "-d", "user"))
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    p12, p8, sparkle = root / "cert.p12", root / "api.p8", root / "sparkle.key"
    p12.write_bytes(cert)
    p8.write_text(key + "\n")
    sparkle.write_text(ed)
    kc = str(root / "signing.keychain-db")
    pw = secrets.token_urlsafe(32)
    security("create-keychain", "-p", pw, kc)
    try:
        security("unlock-keychain", "-p", pw, kc)
        security("list-keychains", "-d", "user", "-s", kc, *original)
        security("import", str(p12), "-k", kc, "-P", password, "-T", "/usr/bin/codesign")
        security("set-key-partition-list", "-S", "apple-tool:,apple:,codesign:", "-s", "-k", pw, kc)
        subprocess.run(["xcrun", "notarytool", "store-credentials", "ludokeep-ci",
                        "--keychain", kc, "--key", p8, "--key-id", key_id,
                        "--issuer", issuer], check=True)
        subprocess.run(["bash", "scripts/release-macos.sh", kc, sparkle], check=True)
    finally:
        security("list-keychains", "-d", "user", "-s", *original)
        security("delete-keychain", kc)
