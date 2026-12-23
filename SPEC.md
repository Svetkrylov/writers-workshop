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

Text analysis uses either a local engine with GGUF weights or a manually configured API. A base URL selects Chat Completions. A full endpoint ending in `/responses` selects Responses. External inference requires an explicit URL and model ID. Credentials are stored separately from project data. Local analysis never falls back to an external server. The app supplies numbered passages and relevant catalog context, then validates quoted evidence against the text. The user reviews suggestions in an analysis draft and can apply them in batches. The separate catalog review runs locally and proposes changes to duplicate records, relationships, and chronology. Each confirmed batch is applied in a transaction.

For an external analysis request, the selected text and the relevant project context go to the configured endpoint. API keys and WebDAV passwords use the operating system's credential store. The WebDAV settings support saving connection details and testing access.

## World encyclopedia

The dedicated [analysis pipeline](crates/archive-core/src/analysis/encyclopedia.rs) extracts facts from target passages and verifies literal quotes. Only unique matches within the current target can repair paragraph numbers. The balanced preset also requests topic details, relationships and an independent review. Detailed mode compares groups of facts and records questions tied to two pieces of evidence. A question disappears if either fact is outside the visible subset. Approval uses the existing draft and catalog transaction.

Migration 011 adds relationship periods, author explanations and original comic pages with normalized panel boxes. Facts carry optional periods and questions in the existing JSON. The portable package includes the additional tables. Model checkpoints are local to the application. An API key never belongs in the project or the checkpoint.

Character resolution uses catalog aliases and source evidence for reordered, abbreviated and inflected names. A shortened name stays separate when multiple full names are plausible. The evidence parser verifies explicit years written with digits or words. Every preset checks relationship candidates separately. A candidate needs positive confirmation of the endpoints, direction and relationship before it can become an edge. A rejected edge can leave a claim marked as uncertain for editorial review.

Relationship verification checks a literal quote that supports the predicate in its original paragraph. It can reconsider unconfirmed or incomplete decisions in smaller groups and use earlier mentions in the same scene, including inflected character names, to resolve the participants or location. Earlier mentions only supply context. This keeps the original paragraph as the disclosure point. Questions about a fact and qualifications of the relationship cannot prove it. A qualification of a separate clause leaves the confirmed relationship eligible. If a valid decision remains missing, the model can select a verbatim excerpt by index instead of copying it. A separate kinship review checks claims based on forms of address, ironic terms or membership in a named family.

Balanced and detailed analysis also reconsider unconfirmed relationship proposals in a bounded window within the same scene and analysis scope. The model may replace an inaccurate label while keeping the participants and direction fixed. A separate verification must confirm the new predicate and the exact quote without reading past that quote's paragraph. The quote can come from an adjacent target paragraph, which then determines when the relation is disclosed. For an unresolved kinship claim the analysis can look for a separate in-scope passage that names both participants and verify it in its own scene. Explicit start and end proposals stay in the regular verification pass.

The [shared projection](crates/archive-core/src/library.rs) first checks which chapters are available and then applies integer years with half-open intervals. A dated observation does not establish a start. Matching ends from separate runs close an unambiguous earlier start in the view. Relative event order remains available in the graph. BFS propagates the intersection of edge intervals and keeps the selected edge IDs before visual limits apply. An unspecified bound can permit a possible path. The app does not infer a conversion between calendars.

The opt-in test `world_model::tests::world_books` reads `iz_bezdny.epub` and `ochen_strashnyj_vlastelin.epub` from `WORLD_BOOKS`, saving copies and checkpoints under `WORLD_OUTPUT`. Set `WORLD_PARAGRAPHS` to bound the sample and `WORLD_PRESET` to quick, balanced or detailed. Set both `WORLD_GGUF` and `WORLD_SERVER` for Vulkan/GPU testing. For an external run, explicitly set `WORLD_API_URL` and `WORLD_API_MODEL` and configure any required credentials for this endpoint in the application. Without a local model or a configured test endpoint and model, this test stops before sending any data. It accepts all suggestions for a round-trip test. They still require editorial review. The separate `comics::tests::vision_page` sends the file named by `WORLD_PICTURE` to the explicitly configured test endpoint and expects a two-panel test page with the year 314.

For an isolated desktop debug build set `WRITER_ARCHIVE_PREVIEW=1` at compile time. The executable will use the adjacent `preview` folder for projects and settings. The optional `prepare_preview` test seeds a new preview folder under `WORLD_OUTPUT` with exported local samples and a GPU profile.

## Demo databases

The Russian and English versions of The Northern Crown are embedded from [`src-slint/assets/demo`](src-slint/assets/demo). Opening the demo creates a local copy for the chosen interface language. The application preserves an existing copy when the demo is reopened. [Demo initialization](src-slint/src/demo_project.rs)
