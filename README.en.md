# Writer's Workshop

[Русский](README.md)

A workspace for writing and source-based research. Draft a manuscript, build a catalog, and cross-reference events, relationships, and places in one project. The app is available in English and Russian.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/v1.19.0/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev/)

![The catalog and a character card in The Northern Crown sample project](src-slint/assets/onboarding/en-catalog-before.png)

## Install and get started

1. Open **Releases** on GitHub and download `Writer-Workshop-<version>-Windows-x64-Setup.exe`. The installer supports Windows 10 and 11 (x64).
2. Run the installer. If it asks you to update the Microsoft Visual C++ Redistributable (x64), install the package from Microsoft and run Setup again. [Microsoft download](https://aka.ms/vc14/vc_redist.x64.exe)
3. Launch the app and choose an interface language. English and Russian are built in.
4. Open **The Northern Crown** or start a new project. The sample includes a manuscript, cards with source references, a timeline, a relationship graph, and maps with markers.

### Android 11 or later

On ARM64 devices, download the APK from **Releases**, open it, and confirm installation. Use `.writerproj` archives to move projects between Android and Windows. Analysis on Android uses a configured external API. [Writer’s Workshop releases](https://github.com/Svetkrylov/writers-workshop/releases)

## Features

- **Manuscripts and notes.** Write and format text, find and replace phrases, and turn a selected passage into a catalog card. Export manuscripts as DOCX, Markdown, TXT, EPUB, or FB2.
- **Sources and catalog.** Import TXT, Markdown, DOCX, EPUB, and FB2. Keep cards for people, places, organizations, and other subjects. Create custom types, subcategories, and tags, then add facts, quotations, and images. Paragraph references take you back to the original passage when you check a fact.
- **Timeline and relationship graph.** Record events with dates or in relative order, connect them to participants, and explore relationships between cards in a graph. Follow a story arc or reconstruct a sequence of events.
- **Maps.** Add map images or diagrams, place markers, and link them to cards. Scroll to zoom and drag to pan. Set your preferred zoom range in Settings.
- **Text analysis.** The optional analysis tool suggests cards, facts, events, and relationships with quotations you can check. Analyze an entire source, individual chapters, or chapter ranges. A second pass can use existing catalog records. Save selected suggestions in batches and return to the rest under **Analysis drafts**. Use a local GGUF model via `llama-server` or connect an OpenAI-compatible API. When you select an external API, the app sends the selected text and relevant project information to that server. API keys and passwords are stored in the operating system's credential store.
- **Project transfer and management.** Export a `.writerproj` archive and open it on another computer through **New project → Import project…**. Customize keyboard shortcuts and remove projects from the list in Settings. Databases for removed projects stay in the storage folder under `.deleted-projects`.

- **Catalog review.** Under **Settings → Analysis → Pipelines and review**, find possible duplicates, check relationships, and refine the timeline. Review runs on your computer, and changes are applied after you confirm them.

## Who it's for

- **Writers.** Keep character profiles and worldbuilding notes alongside your draft. Check when a character learned a key fact, where they were in a chapter, and how their relationships have changed.
- **Investigative journalists.** Organize interview transcripts and text documents, track people and organizations, and reconstruct the order of events. When preparing a story, trace a claim back to the quoted paragraph in its source.
- **Screenwriters.** Compare scene order with the story timeline and track where characters and storylines intersect. Collect location notes alongside the script.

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

[Architecture and data formats](SPEC.md) · [Interface translations](src-slint/i18n/README.md) · [Changelog](CHANGELOG.md)

## Support the project

If Writer's Workshop helps you with your work, you can support its development. [Support the project on Boosty](https://boosty.to/key_of_stars)

## License

Writer's Workshop source code is available under the Apache License 2.0. The author and copyright holder is Svetozar Krylov (Key_of_Stars). [License](LICENSE) · [Copyright notice](NOTICE) · [Third-party materials and licenses](THIRD_PARTY.md)
