# Writer's Workshop

[Русский](README.md)

A desktop workspace for writers. Draft manuscripts, keep notes, and organize the world of your story in a single project. Follow events on a timeline, explore character relationships, and pin locations on a map. Projects are stored on your computer.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/v1.19.0/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev/)

![The catalog and a character card in The Northern Crown sample project](src-slint/assets/onboarding/en-catalog-before.png)

## Install and get started

1. Open **Releases** on GitHub and download `Writer-Workshop-<version>-Windows-x64-Setup.exe`. The installer supports Windows 10 and 11 (x64).
2. Run the installer. If it asks you to update the Microsoft Visual C++ Redistributable (x64), install the package from Microsoft and run Setup again. [Microsoft download](https://aka.ms/vc14/vc_redist.x64.exe)
3. Launch the app and choose an interface language. English and Russian are built in.
4. Open **The Northern Crown** or start a new project. The sample includes a manuscript, cards with source references, a timeline, a relationship graph, and maps with markers.

## Work on a project

- **Manuscripts and notes.** Write and format text, find and replace phrases, and create cards from selected passages. Export manuscripts as DOCX, Markdown, TXT, EPUB, or FB2.
- **Catalog.** Keep track of characters, locations, organizations, and other world details. Create custom card types, subcategories, and tags, then add facts, quotations, and images.
- **Timeline, relationships, and maps.** Record dates and relative event order, explore relationships in a graph, and link cards to map markers.
- **Sources.** Import TXT, Markdown, DOCX, EPUB, and FB2 for reading and analysis.
- **Project transfer.** Export a `.writerproj` archive and open it on another computer using **Import project…**.

## Offline work and text analysis

Editing, browsing, searching, and saving projects work offline. To analyze text, connect an existing `llama-server` and a GGUF model or download compatible files under **Settings → Language models → Local model**. Open **Analysis**, select a source or paste an excerpt, then check the proposed records, facts, and relationships against their quotations before saving.

When you run analysis through an OpenAI-compatible API, the app sends the selected text and relevant project information to your configured server. API keys and passwords are stored in the operating system's credential store.

Under **Settings → Language models → External API**, you can set the generation limit per analysis request. Leave the field blank to use 8,192 tokens for a loopback address and 3,072 for a remote server.

## Build from source

Use stable Rust and the system build tools. On Windows, install Visual Studio Build Tools with C++ support. On macOS, install the Xcode Command Line Tools. On Linux, Slint uses the system graphics stack, and file dialogs use XDG Desktop Portal. [Install Rust](https://rust-lang.org/tools/install/) · [Slint desktop requirements](https://docs.slint.dev/latest/docs/slint/guide/platforms/desktop/)

Run the following command from the repository root.

```sh
cargo run --release --locked --manifest-path src-slint/Cargo.toml
```

```sh
cargo test --locked --manifest-path crates/archive-core/Cargo.toml
cargo test --locked --manifest-path src-slint/Cargo.toml
```

[Architecture and data formats](SPEC.md) · [Interface translations](src-slint/i18n/README.md)

## Support the project

If Writer's Workshop helps you with your writing, you can support its development. [Support the project on Boosty](https://boosty.to/key_of_stars)

## License

Writer's Workshop source code is available under the Apache License 2.0. The author and copyright holder is Svetozar Krylov (Key_of_Stars). [License](LICENSE) · [Copyright notice](NOTICE) · [Third-party materials and licenses](THIRD_PARTY.md)
