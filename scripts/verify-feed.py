"""Check the generated enclosure against the key embedded in the app."""
from pathlib import Path
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

directory, version, public_key = sys.argv[1:]
root = Path(directory)
channel = ET.parse(root / "appcast.xml").find("channel")
ns = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"
if channel.findtext(ns + "bundleIdentifier") != "org.ludokeep.desktop":
    raise SystemExit("Wrong application")
item, = channel.findall("item")
archive = root / f"LudoKeep-{version}-macos-arm64.zip"
url = f"https://github.com/LudoKeep/LudoKeep/releases/download/v{version}/{archive.name}"
enclosure = item.find("enclosure")
if (item.findtext(ns + "version") != version or enclosure.get("url") != url
        or int(enclosure.get("length")) != archive.stat().st_size):
    raise SystemExit("Incorrect appcast version, URL or size")
signature = enclosure.attrib[ns + "edSignature"]
# CryptoKit is shipped with macOS. Verify independently of the CI private key.
with tempfile.TemporaryDirectory() as tmp:
    script = Path(tmp) / "check.swift"
    script.write_text("""
import Foundation
import CryptoKit
let args = CommandLine.arguments
let key = try Curve25519.Signing.PublicKey(rawRepresentation: Data(base64Encoded: args[1])!)
let data = try Data(contentsOf: URL(fileURLWithPath: args[3]))
guard key.isValidSignature(Data(base64Encoded: args[2])!, for: data) else { exit(1) }
""")
    subprocess.run(["xcrun", "swift", script, public_key, signature, archive], check=True)
