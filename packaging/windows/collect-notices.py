"""Assemble license files for the Windows x64 installer or Android ARM64 APK."""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import tomllib
from pathlib import Path


PACKAGING = Path(__file__).resolve().parent
ROOT = PACKAGING.parent.parent
MANIFEST = ROOT / "src-slint" / "Cargo.toml"
WINDOWS = "x86_64-pc-windows-msvc"
ANDROID = "aarch64-linux-android"
SUPPLEMENTS = PACKAGING / "notice-sources"
NOTICE_NAME = re.compile(
    r"(?:licen[cs]es?|copying|copyright|notice|unlicen[cs]e|legal|acknowledg(?:e)?ments?|credits|ofl)"
    r"(?:[._ -].*)?$",
    re.IGNORECASE,
)
UPSTREAM_LICENSES = {
    ("clipboard-win", "5.4.3"): ("clipboard-win-LICENSE.txt",),
    ("lyon_algorithms", "1.0.22"): ("lyon-LICENSE-MIT.txt", "lyon-LICENSE-APACHE.txt"),
    ("lyon_extra", "1.1.0"): ("lyon-LICENSE-MIT.txt", "lyon-LICENSE-APACHE.txt"),
    ("lyon_geom", "1.0.20"): ("lyon-LICENSE-MIT.txt", "lyon-LICENSE-APACHE.txt"),
    ("lyon_path", "1.0.19"): ("lyon-LICENSE-MIT.txt", "lyon-LICENSE-APACHE.txt"),
    ("rspolib", "0.1.2"): ("rspolib-LICENSE.txt",),
    ("taffy", "0.15.1"): ("taffy-LICENSE.txt",),
}


def command(*args):
    return subprocess.check_output(args, cwd=ROOT, encoding="utf-8")


def cargo_packages(offline, target):
    common = ["--locked", "--manifest-path", str(MANIFEST)]
    if offline:
        common.append("--offline")
    tree = command(
        "cargo", "tree", "--target", target, "--edges", "normal,build", "--prefix", "none", "--format", "{p}", *common
    )
    selected = set()
    for line in tree.splitlines():
        package = re.match(r"^(\S+) v(\S+)(?:\s|$)", line)
        if not package:
            raise ValueError(f"Unexpected cargo tree line: {line}")
        selected.add(package.groups())
    packages = {}
    host = re.search(r"^host: (.+)$", command("rustc", "-vV"), re.MULTILINE).group(1)
    for platform in dict.fromkeys((target, host)):
        metadata = json.loads(command(
            "cargo", "metadata", "--format-version", "1", "--filter-platform", platform, *common
        ))
        for package in metadata["packages"]:
            key = (package["name"], package["version"])
            if key in selected:
                if key in packages and package["id"] != packages[key]["id"]:
                    raise ValueError(f"Multiple sources for {key[0]} {key[1]}")
                packages[key] = package
    # Cargo's platform-filtered metadata can omit a host build dependency's
    # optional packages even when cargo tree includes them.
    cargo_home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    for name, version in sorted(selected - packages.keys()):
        manifests = list((cargo_home / "registry" / "src").glob(f"*/{name}-{version}/Cargo.toml"))
        if len(manifests) != 1:
            raise ValueError(f"Missing unambiguous Cargo metadata for {name} {version}")
        manifest, = manifests
        package = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]
        packages[name, version] = {
            "name": name, "version": version, "source": "registry",
            "manifest_path": str(manifest), "license": package.get("license"),
            "license_file": package.get("license-file"),
        }
    return [packages[key] for key in sorted(selected) if packages[key]["source"]]


def crate_notices(package, supplemental=None):
    key = (package["name"], package["version"])
    directory = Path(package["manifest_path"]).parent
    notices = {}
    for path in directory.rglob("*"):
        relative = path.relative_to(directory)
        license_directory = any(part.lower() == "licenses" for part in relative.parts[:-1])
        if path.is_file() and (NOTICE_NAME.fullmatch(path.name) or license_directory):
            notices[relative] = path
    if package["license_file"]:
        declared = directory / package["license_file"]
        notices[Path(declared.name)] = declared
    for name in UPSTREAM_LICENSES.get(key, ()):
        notices[Path("upstream") / name] = SUPPLEMENTS / name
    if supplemental:
        folder = supplemental / f"{key[0]}-{key[1]}"
        for path in folder.glob("*.txt"):
            notices[Path("upstream") / path.name] = path
    if not notices:
        raise ValueError(f"No upstream license text found for {key[0]} {key[1]}")
    return notices


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True, help="New or empty destination directory")
    parser.add_argument("--target", choices=(WINDOWS, ANDROID), default=WINDOWS)
    parser.add_argument("--inno-dir", type=Path, help="Directory containing Inno Setup and license.txt")
    parser.add_argument("--android-native-notices", type=Path, help="NDK, Skia and bundled native licenses")
    parser.add_argument("--android-crate-notices", type=Path, help="Upstream texts omitted from Android crate archives")
    parser.add_argument("--offline", action="store_true", help="Use the local Cargo cache")
    args = parser.parse_args()
    output = args.output.resolve()
    if output.exists() and any(output.iterdir()):
        parser.error("--output must be a new or empty directory")

    if args.target == WINDOWS and not args.inno_dir:
        parser.error("--inno-dir is required for Windows")
    if args.target == ANDROID and (
        not args.android_native_notices or not args.android_native_notices.is_dir()
        or not args.android_crate_notices or not args.android_crate_notices.is_dir()
    ):
        parser.error("Provide the native and supplemental Android crate notice directories")
    packages = cargo_packages(args.offline, args.target)
    sysroot = Path(command("rustc", "--print", "sysroot").strip())
    rust_version = command("rustc", "--version").strip()
    lockfile = tomllib.loads(MANIFEST.with_name("Cargo.lock").read_text(encoding="utf-8"))
    checksums = {(package["name"], package["version"]): package.get("checksum") for package in lockfile["package"]}
    files = {
        Path("LICENSE.txt"): ROOT / "LICENSE",
        Path("NOTICE.txt"): ROOT / "NOTICE",
        Path("toolchain/Rust-COPYRIGHT-library.html"): sysroot / "share/doc/rust/COPYRIGHT-library.html",
    }
    for name in ("golos-text.txt", "inter.txt", "source-serif-4.txt", "slint-royalty-free-2.0.md"):
        files[Path(name)] = ROOT / "src-slint" / "assets" / name
    for name in ("Rust-LICENSE-MIT.txt", "Rust-LICENSE-APACHE.txt"):
        files[Path("toolchain") / name] = SUPPLEMENTS / name
    if args.target == WINDOWS:
        files[Path("toolchain/Inno-Setup-LICENSE.txt")] = args.inno_dir / "license.txt"
        files[Path("toolchain/NOTICES.md")] = PACKAGING / "release-notices.md"
        for name in (
            "Inno-PascalScript-LICENSE.md", "Inno-LZMA-4.40.txt", "Inno-LZMA2.txt",
            "Inno-MPL-1.1.txt", "Inno-LGPL-2.1.txt", "Inno-ChaCha20-LICENSE.txt", "Inno-Hashes.txt",
        ):
            files[Path("toolchain") / name] = SUPPLEMENTS / name
    else:
        for path in sorted(args.android_native_notices.rglob("*")):
            if path.is_file():
                files[Path("toolchain") / path.relative_to(args.android_native_notices)] = path

    lines = [
        "Writer's Workshop third-party notices", "",
        f"Release target: {args.target}", f"Rust toolchain: {rust_version}",
        f"Cargo dependencies: {len(packages)} (normal and build dependencies, including proc macros)", "",
        "LICENSE.txt and NOTICE.txt identify Writer's Workshop and its Apache 2.0 terms.",
        "See toolchain/ for additional credits, license choices and source availability.",
        "Each Cargo package below lists its upstream license declaration and accompanying texts.", "",
    ]
    for package in packages:
        name, version = package["name"], package["version"]
        folder = Path("crates") / f"{name}-{version}"
        lines += [f"{name} {version}", f"  Upstream terms: {package['license'] or package['license_file']}",
                  f"  Source: https://crates.io/crates/{name}/{version}"]
        if package["license"] == "MPL-2.0":
            registry = Path(package["manifest_path"]).parents[1]
            archive = registry.parents[1] / "cache" / registry.name / f"{name}-{version}.crate"
            if not archive.is_file() or hashlib.sha256(archive.read_bytes()).hexdigest() != checksums[name, version]:
                parser.error(f"The Cargo cache is missing the verified source archive for {name} {version}")
            destination = Path("source") / archive.name
            files[destination] = archive
            lines.append(f"  MPL source archive (gzip tar): {destination.as_posix()}")
        for relative, source in sorted(crate_notices(package, args.android_crate_notices).items()):
            destination = folder / relative
            files[destination] = source
            lines.append(f"  {destination.as_posix()}")
        lines.append("")

    missing = [str(file) for file in files.values() if not file.is_file()]
    if missing:
        parser.error("Missing notice inputs:\n" + "\n".join(missing))
    for relative, source in files.items():
        destination = output / relative
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, destination)
    (output / "NOTICES.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"Collected {len(files) + 1} files for {len(packages)} Cargo packages in {output}")


if __name__ == "__main__":
    main()
