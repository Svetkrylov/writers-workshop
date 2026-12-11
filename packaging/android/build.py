#!/usr/bin/env python3
import argparse
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tomllib
import zipfile


def run(command, **kwargs):
    displayed = ["<password>" if str(argument).startswith("pass:") else str(argument) for argument in command]
    for index, argument in enumerate(command[:-1]):
        if argument == "-storepass":
            displayed[index + 1] = "<password>"
    print("+", " ".join(displayed), flush=True)
    subprocess.run(list(map(str, command)), check=True, **kwargs)


def executable(folder, name):
    return folder / (name + (".exe" if os.name == "nt" else ""))


def extract_icon(source, destination):
    data = source.read_bytes()
    if len(data) < 6:
        raise ValueError("Invalid application icon")
    count = struct.unpack_from("<H", data, 4)[0]
    images = []
    for index in range(count):
        offset = 6 + index * 16
        width, height, _, _, _, _, size, start = struct.unpack_from("<BBBBHHII", data, offset)
        payload = data[start:start + size]
        if payload.startswith(b"\x89PNG\r\n\x1a\n"):
            images.append(((width or 256) * (height or 256), payload))
    if not images:
        raise ValueError("The Windows icon has no PNG image for Android")
    destination.parent.mkdir(parents=True, exist_ok=True)
    destination.write_bytes(max(images, key=lambda image: image[0])[1])


def link_android(arguments):
    """Use one compatible libc++ for Skia and the Android native activity."""
    static_cpp = {"-lc++_static", "-lc++abi"}
    windows = os.name == "nt"
    normalized = []
    converted_files = []
    try:
        for argument in arguments:
            if not argument.startswith("@"):
                if argument not in static_cpp:
                    normalized.append(argument)
                continue
            response = Path(argument[1:])
            entries = response.read_text(encoding="utf-8").splitlines()
            decoded = [re.sub(r"\\(.)", r"\1", entry) for entry in entries]
            converted = response.with_name(response.name + ".clang")
            converted.write_text(
                "\n".join(
                    subprocess.list2cmdline([entry]) if windows else shlex.quote(entry)
                    for entry in decoded if entry not in static_cpp
                ),
                encoding="utf-8",
            )
            converted_files.append(converted)
            normalized.append("@" + str(converted))
        quoting = "windows" if windows else "posix"
        return subprocess.call([
            os.environ["WRITER_ARCHIVE_ANDROID_CLANG"], "--target=aarch64-linux-android30",
            f"--rsp-quoting={quoting}", "-nostdlib++", "-Wl,-z,max-page-size=16384",
            *normalized, "-Wl,-z,defs,--no-as-needed", os.environ["WRITER_ARCHIVE_ANDROID_CPP_RUNTIME"],
        ])
    finally:
        for converted in converted_files:
            converted.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description="Build the Android 11+ arm64 APK")
    parser.add_argument("--skip-rust", action="store_true", help="Reuse the existing Android cdylib")
    parser.add_argument("--unsigned", action="store_true", help="Build an aligned APK for external release signing")
    parser.add_argument("--notices", type=Path, help="Include this Android license directory in the APK")
    args = parser.parse_args()
    if args.notices and not (args.notices / "NOTICES.txt").is_file():
        parser.error("--notices must contain NOTICES.txt")
    root = Path(__file__).absolute().parents[2]
    manifest = root / "src-slint" / "Cargo.toml"
    version = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]["version"]
    major, minor, patch = (int(part) for part in version.split("."))
    version_code = major * 10_000 + minor * 100 + patch
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", root / "src-slint" / "target")).absolute()
    sdk = Path(os.environ.get("ANDROID_HOME", root / ".local-tools" / "android-sdk"))
    ndk_value = os.environ.get("ANDROID_NDK_ROOT")
    ndk = Path(ndk_value) if ndk_value else Path()
    if not ndk_value or not ndk.is_dir():
        candidates = sorted((sdk / "ndk").glob("*"))
        ndk = candidates[-1] if candidates else Path()
    build_tools = sdk / "build-tools" / "35.0.0"
    android_jar = sdk / "platforms" / "android-35" / "android.jar"
    for path in (ndk, build_tools, android_jar):
        if not path.exists():
            raise SystemExit(f"Missing Android build dependency: {path}")
    print(f"Android SDK: {sdk}")
    print(f"Android NDK: {ndk}")

    target = "aarch64-linux-android"
    prebuilt = {
        ("Windows", "AMD64"): "windows-x86_64",
        ("Linux", "x86_64"): "linux-x86_64",
        ("Darwin", "arm64"): "darwin-x86_64",
        ("Darwin", "x86_64"): "darwin-x86_64",
    }.get((platform.system(), platform.machine()))
    if not prebuilt:
        raise SystemExit(f"Unsupported build host: {platform.system()} {platform.machine()}")
    ndk_bin = ndk / "toolchains" / "llvm" / "prebuilt" / prebuilt / "bin"
    clang = ndk_bin / (target + "30-clang")
    clangxx = ndk_bin / (target + "30-clang++")
    ar = executable(ndk_bin, "llvm-ar")
    if os.name == "nt":
        clang = clang.with_name(clang.name + ".cmd")
        clangxx = clangxx.with_name(clangxx.name + ".cmd")

    bundled_runtime = root / ".local-tools" / "android-ndk30-runtime" / "libc++_shared.so"
    ndk_runtime = ndk_bin.parent / "sysroot" / "usr" / "lib" / target / "libc++_shared.so"
    cpp_runtime = Path(os.environ.get(
        "WRITER_ARCHIVE_ANDROID_CPP_RUNTIME",
        bundled_runtime if bundled_runtime.is_file() else ndk_runtime,
    )).resolve()
    if not cpp_runtime.is_file():
        raise SystemExit(f"Missing Android C++ runtime: {cpp_runtime}")
    cpp_exports = subprocess.check_output([
        executable(ndk_bin, "llvm-nm"), "--dynamic", "--defined-only", cpp_runtime,
    ], text=True, encoding="utf-8")
    if "_ZNSt6__ndk113__hash_memoryEPKvm" not in cpp_exports:
        raise SystemExit("Set WRITER_ARCHIVE_ANDROID_CPP_RUNTIME to an arm64 libc++_shared.so compatible with the bundled Skia build.")
    print(f"Android C++ runtime: {cpp_runtime}")

    cargo = shutil.which("cargo")
    if not cargo:
        cargo = root / ".local-tools" / "cargo" / "bin" / "cargo.exe"
    environment = os.environ.copy()
    environment.update({
        "ANDROID_HOME": str(sdk),
        "ANDROID_NDK": str(ndk),
        "ANDROID_NDK_ROOT": str(ndk),
        "ANDROID_PLATFORM": "android-35",
        "ANDROID_JAR": str(android_jar),
        "CC_aarch64_linux_android": str(clang),
        "CXX_aarch64_linux_android": str(clangxx),
        "AR_aarch64_linux_android": str(ar),
        "CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER": os.environ.get("WRITER_ARCHIVE_ANDROID_LINKER", str(clangxx)),
        "CARGO_TARGET_AARCH64_LINUX_ANDROID_AR": str(ar),
        "WRITER_ARCHIVE_ANDROID_CPP_RUNTIME": str(cpp_runtime),
    })
    if not args.skip_rust:
        if "WRITER_ARCHIVE_ANDROID_LINKER" not in os.environ:
            work_tools = target_dir / "android-apk-tools"
            work_tools.mkdir(parents=True, exist_ok=True)
            if os.name == "nt":
                wrapper = work_tools / "link-aarch64.cmd"
                wrapper.write_text(
                    '@echo off\n"%WRITER_ARCHIVE_ANDROID_PYTHON%" "%WRITER_ARCHIVE_ANDROID_BUILD%" --link-android %*\n',
                    encoding="ascii",
                )
            else:
                wrapper = work_tools / "link-aarch64"
                wrapper.write_text(
                    '#!/bin/sh\nexec "$WRITER_ARCHIVE_ANDROID_PYTHON" "$WRITER_ARCHIVE_ANDROID_BUILD" --link-android "$@"\n',
                    encoding="ascii",
                )
                wrapper.chmod(0o755)
            environment["WRITER_ARCHIVE_ANDROID_CLANG"] = str(executable(ndk_bin, "clang++"))
            environment["WRITER_ARCHIVE_ANDROID_PYTHON"] = sys.executable
            environment["WRITER_ARCHIVE_ANDROID_BUILD"] = str(Path(__file__).absolute())
            environment["CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"] = str(wrapper)
        run([
            cargo, "build", "--release", "--locked", "--manifest-path",
            manifest, "--target", target, "--lib",
        ], cwd=root, env=environment)

    work = target_dir / "android-apk"
    classes = work / "classes"
    dex = work / "dex"
    resources = root / "packaging" / "android" / "res"
    generated_resources = work / "res"
    shutil.rmtree(classes, ignore_errors=True)
    shutil.rmtree(dex, ignore_errors=True)
    classes.mkdir(parents=True)
    dex.mkdir(parents=True)
    extract_icon(root / "packaging" / "windows" / "branding" / "workshop.ico", generated_resources / "mipmap-xxxhdpi" / "workshop.png")

    javac = shutil.which("javac")
    compiler = [javac] if javac else [shutil.which("java") or "java", "-m", "jdk.compiler/com.sun.tools.javac.Main"]
    run(compiler + [
        "-source", "8", "-target", "8", "-bootclasspath", android_jar,
        "-d", classes, root / "packaging" / "android" / "WorkshopActivity.java",
    ], cwd=root)
    java = shutil.which("java") or "java"
    run([
        java, "-cp", build_tools / "lib" / "d8.jar", "com.android.tools.r8.D8",
        "--min-api", "30", "--output", dex,
    ] + [path for path in classes.rglob("*.class")], cwd=root)

    def relative(path):
        try:
            return os.path.relpath(path, root)
        except ValueError:
            # The SDK or Cargo target directory may be on another Windows drive.
            return str(path)

    aapt = executable(build_tools, "aapt2")
    compiled_resources = work / "resources.zip"
    compiled_icon = work / "icon.zip"
    unsigned = work / "unsigned.apk"
    run([aapt, "compile", "--dir", relative(resources), "-o", relative(compiled_resources)], cwd=root)
    run([aapt, "compile", "--dir", relative(generated_resources), "-o", relative(compiled_icon)], cwd=root)
    run([
        aapt, "link", "-I", relative(android_jar),
        "--manifest", "packaging/android/AndroidManifest.xml",
        "--version-code", version_code, "--version-name", version,
        relative(compiled_resources), relative(compiled_icon), "-o", relative(unsigned),
    ], cwd=root)
    with zipfile.ZipFile(unsigned, "a", zipfile.ZIP_DEFLATED) as package:
        package.write(dex / "classes.dex", "classes.dex")
        package.write(
            target_dir / target / "release" / "libwriter_archive_slint.so",
            "lib/arm64-v8a/libwriter_archive_slint.so",
        )
        package.write(cpp_runtime, "lib/arm64-v8a/libc++_shared.so")
        if args.notices:
            for file in sorted(args.notices.rglob("*")):
                if file.is_file():
                    name = file.relative_to(args.notices).as_posix()
                    package.write(file, f"assets/licenses/{name}")

    aligned = work / "aligned.apk"
    run([executable(build_tools, "zipalign"), "-f", "-P", "16", "4", relative(unsigned), relative(aligned)], cwd=root)
    if args.unsigned:
        print(f"Aligned unsigned APK: {aligned}")
        return
    keystore = Path(os.environ.get("WRITER_ARCHIVE_KEYSTORE", work / "workshop-debug.keystore"))
    store_pass = os.environ.get("WRITER_ARCHIVE_KEYSTORE_PASSWORD", "workshop-debug")
    key_alias = os.environ.get("WRITER_ARCHIVE_KEY_ALIAS", "workshop")
    if not keystore.exists():
        keytool = shutil.which("keytool")
        if not keytool:
            raise SystemExit("keytool is required to create the local APK signing key")
        run([
            keytool, "-genkeypair", "-keystore", keystore, "-storepass", store_pass,
            "-alias", key_alias, "-keyalg", "RSA", "-keysize", "2048", "-validity", "10000",
            "-dname", "CN=Writer's Workshop Development",
        ], cwd=root)
    output = root / "dist" / "android" / f"Writer-Workshop-{version}-Android11-arm64.apk"
    output.parent.mkdir(parents=True, exist_ok=True)
    signer = build_tools / "lib" / "apksigner.jar"
    run([
        java, "-cp", signer, "com.android.apksigner.ApkSignerTool", "sign",
        "--ks", keystore, "--ks-pass", f"pass:{store_pass}",
        "--ks-key-alias", key_alias, "--out", output, aligned,
    ], cwd=root)
    run([java, "-cp", signer, "com.android.apksigner.ApkSignerTool", "verify", "--verbose", output], cwd=root)
    run([aapt, "dump", "badging", relative(output)], cwd=root)
    print(f"APK: {output}")


if __name__ == "__main__":
    if sys.argv[1:2] == ["--link-android"]:
        sys.exit(link_android(sys.argv[2:]))
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
