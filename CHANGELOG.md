# Changelog / История изменений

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
