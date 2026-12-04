# Writer's Workshop Windows release notices

## Rust and Cargo

`../NOTICES.txt` identifies the Windows x64 Cargo packages by name and version and points to their original license and notice files. It includes build dependencies and procedural macros alongside runtime dependencies. The Rust standard library notices from the build toolchain are in [Rust-COPYRIGHT-library.html](Rust-COPYRIGHT-library.html). The Rust project licenses are [MIT](Rust-LICENSE-MIT.txt) and [Apache 2.0](Rust-LICENSE-APACHE.txt).

### Selected terms and source availability

- **Slint** is used under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0. Writer's Workshop displays the official `AboutSlint` widget in its main sidebar's **About** dialog. The other Slint licenses in the crate records are upstream alternatives. [Selected license](../slint-royalty-free-2.0.md)
- **`option-ext` 0.2.0** is available under the Mozilla Public License 2.0. Its source is available without charge in [`option-ext-0.2.0.crate`](../source/option-ext-0.2.0.crate), a gzip-compressed tar archive. The archive is also available from the [crates.io distribution server](https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate). [MPL 2.0](../crates/option-ext-0.2.0/LICENSE.txt)
- **SQLite** is compiled from the amalgamation supplied by `libsqlite3-sys` through its `bundled` feature. The SQLite authors dedicated the amalgamation to the public domain. The Rust wrapper retains its own license in the Cargo package records. [SQLite copyright](https://sqlite.org/copyright.html)
- **Lyon** publishes its Apache notice with a reference to the full Apache 2.0 terms. The full terms are available in [LICENSE.txt](../LICENSE.txt).

## Installer components

The installer uses the official Inno Setup 6.7.4 compiler and redistributable installer binaries. The installer scripts are made using **RemObjects Pascal Script**, available from [RemObjects Pascal Script](https://github.com/remobjects/pascalscript). The exact versions of the Pascal Script code, the installer loader's LZMA SDK 4.40 code, and the 7-Zip Delphi interface used by Inno Setup are available without charge in the [Inno Setup 6.7.4 source archive](https://codeload.github.com/jrsoftware/issrc/zip/refs/tags/is-6_7_4).

- [Inno Setup license](Inno-Setup-LICENSE.txt) and [RemObjects Pascal Script license](Inno-PascalScript-LICENSE.md)
- [LZMA SDK 4.40 notice and linking exception](Inno-LZMA-4.40.txt), [LGPL 2.1 text](Inno-LGPL-2.1.txt), and [LZMA2 decoder public-domain notice](Inno-LZMA2.txt)
- [Mozilla Public License 1.1](Inno-MPL-1.1.txt) for the 7-Zip Delphi interface derived from [d7zip](https://github.com/geoffsmith82/d7zip)
- [ChaCha20 upstream license](Inno-ChaCha20-LICENSE.txt) and [hash implementation notices](Inno-Hashes.txt)
- The Russian installer messages are translated by Dmitry Kann. [Russian.isl attribution](https://github.com/jrsoftware/issrc/blob/is-6_7_4/Files/Languages/Russian.isl)

## Microsoft Visual C++ runtime

The system `vcruntime140.dll` is copyright Microsoft Corporation and is governed by Microsoft software license terms. The standard Writer's Workshop installer uses the runtime installed with Microsoft's Visual C++ Redistributable (x64). If Setup requests the runtime, obtain it from [Microsoft](https://aka.ms/vc14/vc_redist.x64.exe). An installer compiled with an authorized app-local runtime depends on the publisher's separate redistribution grant. See the [Visual Studio 2026 REDIST list](https://learn.microsoft.com/en-us/visualstudio/releases/2026/redistribution#visual-c-runtime-files) and the [Visual Studio license directory](https://visualstudio.microsoft.com/license-terms/).

## Bundled fonts and sample project

Inter, Golos Text and Source Serif 4 are distributed with their [Inter](../inter.txt), [Golos Text](../golos-text.txt) and [Source Serif 4](../source-serif-4.txt) SIL Open Font License 1.1 notices. The Northern Crown sample maps use project-created labels and layouts over terrain images rendered using [Stable Diffusion 1.5](https://huggingface.co/Comfy-Org/stable-diffusion-1.5) and [ControlNet 1.1 Canny](https://huggingface.co/lllyasviel/ControlNet-v1-1). The optional model checkpoints and external inference engines are downloaded separately.
