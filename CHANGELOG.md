# Changelog / История изменений

## 0.3.17 — 2026-12-23

### Русский

**Обновлённая сборка 0.3.17.** Если 0.3.17 уже установлена, скачайте новый установщик или APK вручную. Номер версии не изменился, поэтому встроенная проверка обновлений не предложит эту сборку.

- **Внешний API.** Подключение настраивается вручную в разделе «Настройки → Языковые модели → Внешний API». Укажите URL сервера, идентификатор модели и при необходимости ключ. Перед запуском проверьте, какому серверу вы передаёте материалы проекта.
- **Оформление Windows.** В разделе «Настройки → Интерфейс» выберите «Классический», «Кабинет», «Редакция» или «Атлас». Для каждого варианта можно сохранить свои цвета и включить смену темы вслед за Windows.
- **Работа с текстом.** В трёх новых вариантах кнопка «Фокус» скрывает панели редактора. Нажмите Esc, чтобы вернуться. В «Атласе» откройте «Контекст» для перехода к выбранной карточке или источнику.
- **Навигация.** «Энциклопедия» отмечена глобусом во всех меню. Большие каталоги отрисовывают только строки рядом с видимой областью. В «Атласе» можно развернуть граф и закрепить список меток рядом с картой на широком экране.

**Перед обновлением экспортируйте проекты в .writerproj.** При открытии версия 0.3.17 обновляет формат проекта. В старой версии он может больше не открыться.

- **Энциклопедия мира.** В главном меню появился отдельный раздел, связанный с каталогом. В статьях можно проверить сведения по абзацам книги и кадрам комикса, перейти к связанным карточкам и дополнить статью по материалам следующих томов.
- **Анализ.** Улучшены сопоставление вариантов имён, распознавание дат, записанных словами, и проверка направления связей. Перед сохранением проверьте выводы модели и ссылки на источники.
- **Связи и хронология.** В энциклопедии и графе можно выбрать год мира и последнюю прочитанную главу. Связь видна с момента начала до момента окончания, не включая его. Доступны поиск пути и сравнение двух лет.
- **Манга и комиксы.** Можно импортировать страницы и CBZ, указать порядок чтения, проверить границы кадров, реплики и визуальные описания. На Windows распознавание текста использует системный OCR.
- **MCP на компьютере.** Через «Настройки → Хранилище → MCP» подключите ИИ-клиент к одному проекту или ко всему хранилищу. Запись включается отдельно. Клиент может создавать проекты и редактировать карточки, статьи, связи, карты и рукописи.

### English

**Updated 0.3.17 build.** If you already have 0.3.17, download the new installer or APK manually. The version number is unchanged, so the built-in update check will skip this build.

- **External API.** Set up the connection manually under Settings → Language models → External API. Enter the server URL, model ID and a key if required. Check the destination before sending project data.
- **Windows layouts.** Choose Classic, Study, Editorial or Atlas under Settings → Interface. Each layout remembers its colors and can follow the Windows theme.
- **Writing.** Focus hides the editor panels in the three new layouts. Press Esc to return. In Atlas, open Context to jump to the selected record or source.
- **Navigation.** Look for the globe to open the Encyclopedia in every menu. Long catalogs render only rows near the viewport. In Atlas, expand the graph or dock the marker list beside a wide map.

**Export your projects as .writerproj files before upgrading.** Version 0.3.17 updates the project format on opening. Older versions may no longer be able to open the updated project.

- **World encyclopedia.** Open the new Encyclopedia section from the main menu. Follow references to book paragraphs and comic panels, browse related catalog entries and extend articles with evidence from later volumes.
- **Analysis.** Improved name matching, recognition of years written in words and relationship direction checks. Review the model’s conclusions and references before saving.
- **Relationships and chronology.** Select a world year and the latest chapter read in the encyclopedia and graph. Relationships include the start and exclude the end. Trace paths and compare two years.
- **Manga and comics.** Import pages and CBZ archives, choose a reading direction and review panel boundaries, dialogue and visual descriptions. Windows supports system OCR.
- **Desktop MCP.** Use Settings → Storage → MCP to connect an AI client to one project or the entire project folder. Enable writing separately to create projects and edit entries, articles, relationships, maps and manuscripts.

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
