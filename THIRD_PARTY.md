# Third-party materials and licenses

## Bundled fonts

The three embedded fonts are distributed under the SIL Open Font License 1.1. Retain the copyright and license text when redistributing them, including in an installer. Source Serif 4 reserves the font name “Source”.

| Font | Copyright and license | Upstream |
| --- | --- | --- |
| Inter 4.001 | [Inter license](src-slint/assets/inter.txt) | [Inter project](https://github.com/rsms/inter) |
| Golos Text 2.005 | [Golos Text license](src-slint/assets/golos-text.txt) | [Golos Text project](https://github.com/googlefonts/golos-text) |
| Source Serif 4.005 | [Source Serif 4 license](src-slint/assets/source-serif-4.txt) | [Adobe Source Serif](https://github.com/adobe-fonts/source-serif/blob/release/LICENSE.md) |

## The Northern Crown demo

The two SQLite files under [`src-slint/assets/demo`](src-slint/assets/demo) contain the Russian and English editions of the fictional sample. Its maps use project-created layouts and labels over terrain images rendered with Stable Diffusion 1.5 and ControlNet 1.1 Canny. The resulting images are stored inside the demo databases. The tutorial screenshots show the sample project and synthetic examples. Model checkpoints are obtained separately.

- [Stable Diffusion 1.5 model card](https://huggingface.co/Comfy-Org/stable-diffusion-1.5) and [CreativeML Open RAIL-M license](https://huggingface.co/spaces/CompVis/stable-diffusion-license)
- [ControlNet 1.1 model card](https://huggingface.co/lllyasviel/ControlNet-v1-1) and [FP16 model source](https://huggingface.co/comfyanonymous/ControlNet-v1-1_fp16_safetensors)

## Slint and binary distribution

- The desktop UI uses [Slint 1.19.0](https://github.com/slint-ui/slint/tree/v1.19.0) under the [Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0](https://github.com/slint-ui/slint/blob/v1.19.0/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md). **About** in the main sidebar opens the official `AboutSlint` widget. Its **Licenses and notices** view shows the [bundled Slint license](src-slint/assets/slint-royalty-free-2.0.md), the application's Apache 2.0 license and copyright notice, and the bundled font licenses. The README pages also display the Made with Slint badge in accordance with the [Slint brand guidelines](https://slint.dev/brand-guidelines).
- The [Windows notice collector](packaging/windows/collect-notices.py) uses the desktop lockfile to assemble the license files for the Windows x64 Cargo dependency tree, the Rust standard library and the installer components. The installer copies them to `Licenses` and adds a Start menu shortcut to the index. The package includes the original source archive for the MPL 2.0 crate `option-ext`. [Additional release notices](packaging/windows/release-notices.md)
- Android releases include a separate notices archive and copy its contents into the APK under `assets/licenses`. It includes the Android Cargo dependency notices, the Skia attribution, and the license notices for the distributed `libc++_shared.so` from Android NDK r30.
- The Windows installer defaults to the system Microsoft Visual C++ Redistributable (x64). Install it from Microsoft when prompted. A build with `/DVCRuntime=<path>` bundles the app-local DLL and requires the publisher's applicable Microsoft redistribution rights. [Microsoft download](https://aka.ms/vc14/vc_redist.x64.exe) · [Visual Studio 2026 REDIST list](https://learn.microsoft.com/en-us/visualstudio/releases/2026/redistribution#visual-c-runtime-files)

## Collecting notices for the Windows installer

Run the collector with Python 3.11 or later and the same Rust toolchain as the release build. Install the Rust documentation component for the standard-library notices. Pass the Inno Setup directory containing `ISCC.exe` and `license.txt`.

```powershell
python packaging/windows/collect-notices.py --output dist/windows/DependencyNotices --inno-dir $InnoSetupDirectory
```

Pass the absolute output directory to ISCC as `/DDependencyNotices=<path>`. For a target-specific release build, pass `/DAppSource=<path>` pointing to the release executable. The installer's default executable path is the output of `cargo build --release --locked --manifest-path src-slint/Cargo.toml`. When changing toolchains, set `/DVCRuntimeMinimum=<version>` to the minimum system runtime validated with the build.
