# Changelog / История изменений

## 0.3.16 — 2026-12-11

### Русский

- **Android 11+ (ARM64).** Первый публичный выпуск. Нижняя навигация, крупные элементы управления, полноэкранный просмотр графа и карт и адаптированный редактор для телефона.
- **Проекты и анализ.** Android открывает и экспортирует архивы `.writerproj` через системный диалог и поддерживает анализ через настроенный внешний API. Анализ локальными моделями доступен в настольной сборке.
- **Windows x64.** В релизе сохранены проверка обновлений при запуске, уведомление со списком изменений и улучшения анализа и проверки картотеки из 0.3.15.

### English

- **Android 11+ (ARM64).** First public release. Bottom navigation, larger controls, full-screen relationship graph and maps, and a manuscript editor adapted for phones.
- **Projects and analysis.** Use the system file picker to open and export `.writerproj` archives. Android supports analysis through a configured external API. Local model analysis is available in the desktop build.
- **Windows x64.** Includes the startup update check, release notes notification, and the text analysis and catalog review improvements introduced in 0.3.15.

## 0.3.15 — 2026-12-11

### Русский

- **Анализ текста.** Улучшены деление на сцены, привязка цитат и сверка событий и связей. Обычный лимит фрагмента увеличен до 16 КиБ, а для локальной модели можно настроить параллельные слоты с учётом доступного контекста.
- **Проверка картотеки.** Новый локальный разбор находит возможные дубли, проверяет связи и хронологию, распознаёт реальные и вымышленные календари. Отмеченные исправления применяются после подтверждения.
- **Интерфейс.** Добавлен поиск в длинных списках, в том числе по источникам и предложениям анализа. В редакторе можно анализировать выделенный текст. Уточнено отображение связей на графе.
- **Windows.** Архивы `.writerproj` можно открывать из Проводника. Приложение проверяет обновления при запуске и показывает версию, кнопку обновления и список изменений. Ручная проверка также доступна в настройках. Перед запуском установщика проверяется SHA-256.

### English

- **Text analysis.** Improved scene splitting, quotation matching, and verification of events and relationships. The standard fragment limit is now 16 KiB, and local model slots can be configured within the available context.
- **Catalog review.** A new local review finds possible duplicates, checks relationships and chronology, and recognizes real and fictional calendars. Selected corrections are applied after confirmation.
- **Interface.** Added search to long lists, including sources and analysis proposals. The editor can analyze selected text. Improved how relationships are shown in the graph.
- **Windows.** Open `.writerproj` archives from File Explorer. The app checks for updates on startup and shows the version, an Update button, and release notes. Manual checks are also available in Settings. Setup runs after SHA-256 verification.

## 0.3.14 — 2026-12-06

### Русский

- **Черновики анализа.** Разборы остаются доступны после перезапуска. Можно отметить предложения по одному или диапазоном, сохранить выбранное и позже вернуться к остальным. Черновики входят в экспорт проекта.
- **Восстановление анализа.** При повторном запуске того же разбора приложение использует сохранённые ответы на совпадающие запросы. Для источников заголовки глав и ссылки на исходные абзацы сохраняются при анализе текста до 32 МиБ.
- **Качество разбора.** Улучшена сверка цитат, предположений и принадлежности фактов. В быстром пресете параллельные запросы сохраняют порядок хронологии.
- **Интерфейс.** Добавлены настраиваемые горячие клавиши, сочетания для отметки предложений и сворачиваемое боковое меню.

### English

- **Analysis drafts.** Drafts remain available after restart. Mark suggestions individually or by range, save the selected items, and return to the rest later. Project exports include drafts.
- **Analysis recovery.** Rerunning the same analysis reuses saved responses to matching requests. Analysis retains chapter selection and references to original paragraphs for sources up to 32 MiB.
- **Analysis quality.** Improved checks for quotations, tentative claims, and fact attribution. The Quick preset preserves timeline order when requests run in parallel.
- **Interface.** Added configurable keyboard shortcuts, keyboard modifiers for marking suggestions, and a collapsible sidebar.

## 0.3.13 — 2026-12-04

### Русский

- **Анализ.** Добавлены три пресета, отдельные размеры фрагментов для локальной модели и API, пауза и возобновление в текущем сеансе. Для облачного быстрого разбора доступно до 24 КиБ на фрагмент.
- **Повторный анализ.** Можно выбрать главу, диапазон или список глав внутри одного источника и сверить их с картотекой проекта. Уточнения сохраняют ссылки на исходные абзацы.
- **Интерфейс.** Экран анализа стал компактнее. Параметры вынесены в настройки анализа, а справка открывается отдельной кнопкой.
- **Проекты и карты.** Импорт перенесён в форму нового проекта. Удалённые проекты сохраняются в папке `.deleted-projects`. Карты можно удалять, масштабировать колёсиком и перетаскивать мышью. Диапазон масштаба настраивается до 20 000%.

### English

- **Analysis.** Added three presets, separate fragment sizes for local models and the API, and in-session pause and resume. Quick analysis via API supports fragments up to 24 KiB.
- **Reanalysis.** Select a chapter, range, or list within one source and compare it with project records. Refinements retain references to the original paragraphs.
- **Interface.** Streamlined the Analysis screen and moved configuration and help into separate dialogs.
- **Projects and maps.** Moved import into the New project form. Removed projects are kept in `.deleted-projects`. Maps support deletion, wheel zoom, and drag-to-pan, with configurable zoom up to 20,000%.
