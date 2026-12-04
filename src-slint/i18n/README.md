# Interface translations

Open **Settings → Appearance → Language → Save template** or copy [en.json](en.json). Change `code` to a language tag such as `fr` or `pt-br` and set `name` to the name shown in the selector. Russian and English are built in.

Translate the values in `messages`. Keep the Russian keys, spacing, and JSON escapes as supplied. Keep placeholders such as `{year}` and `{}`. Named placeholders can be reordered. To reorder unnamed placeholders, use `{0}`, `{1}`, and so on. Omitted entries use the English translation when one is available.

Save as UTF-8 JSON, then use **Import translation** on the Language page. The app copies the file into the `translations` directory in its settings folder. Import the same language code again to update your translation. The app selects the imported language and remembers it between launches.
