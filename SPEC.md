# Writer's Workshop architecture

## Components

- [`src-slint`](src-slint) contains the Rust application and shared Slint interface for desktop and Android. It handles editing, navigation, settings, project transfer, and optional model integrations.
- [`crates/archive-core`](crates/archive-core) contains the shared Rust library. It defines the world model, SQLite storage and migrations, source import, manuscript storage, and the analysis pipeline.
- [`packaging/windows`](packaging/windows) contains the Windows executable resources, `.writerproj` association, and Inno Setup script.
- [`packaging/android`](packaging/android) contains the Android 11+ ARM64 manifest, activity, resources, and APK build script. The Android app uses the system file picker and Android Keystore.

## Project storage and transfer

Each project has its own SQLite database. It contains the catalog, sources, manuscript drafts, timeline data, relationships, and maps. The catalog records can refer to source paragraphs. Map markers can link back to catalog records. The project schema evolves through [numbered migrations](crates/archive-core/migrations).

The portable `.writerproj` format is a ZIP archive containing `manifest.json` and a SQLite snapshot named `project.sqlite3`. Import creates a new local project copy. Application preferences and saved credentials are stored outside the project. [Project archive implementation](crates/archive-core/src/transfer.rs)

## Analysis and external services

Text analysis uses either a local `llama-server` with GGUF weights or a user-configured OpenAI-compatible endpoint. The app supplies numbered passages and relevant catalog context, then validates quoted evidence against the text. The user reviews suggestions in an analysis draft and can apply them in batches. The separate catalog review runs locally and proposes changes to duplicate records, relationships, and chronology. Each confirmed batch is applied in a transaction.

For an external analysis request, the selected text and the relevant project context go to the configured endpoint. API keys and WebDAV passwords use the operating system's credential store. The WebDAV settings support saving connection details and testing access.

## Demo databases

The Russian and English versions of The Northern Crown are embedded from [`src-slint/assets/demo`](src-slint/assets/demo). Opening the demo creates a local copy for the chosen interface language. The application preserves an existing copy when the demo is reopened. [Demo initialization](src-slint/src/demo_project.rs)
