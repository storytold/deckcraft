# Translation files

> **Last reviewed:** 2026-11-29 · **Last updated:** 2026-11-29 · **Change:** major (created: Preferences › Interface language can export a translation template and import a filled-in file as a new language, without a code change)

DeckCraft's interface languages normally come from the shared
[craft-i18n](https://github.com/storytold/craft-i18n) catalogs. Translation files are the second
way in: anyone can translate the interface into a language DeckCraft doesn't ship, and install it
on their own machine.

1. **Preferences › Interface language › Download translation template** writes
   `deckcraft-translation-template.json`: every translatable string with its English text.
2. Fill in `target.code`, `target.name` and each `translation`, by hand or with an AI assistant
   (the file explains itself to one in its `instructions`).
3. **Import translation** checks the file and installs the language. It is offered in the language
   list at once, no restart, and kept for the next start.
4. **Remove this language** (shown for an installed language) removes it again.

The same actions are the commands `app.downloadTranslationTemplate {path?}`,
`app.importTranslation {text? | path?}`, `app.removeLanguage {code}` and `app.language {language}`
(control channel and MCP).

## The file

```json
{
  "format": "deckcraft-translation",
  "version": 1,
  "app": "DeckCraft",
  "app_version": "0.19.0",
  "target": { "code": "pt-br", "name": "Português (Brasil)" },
  "instructions": ["…"],
  "strings": [
    {
      "id": "102cecce87b6fe34",
      "context": "",
      "source": "Open {name}…",
      "plural": false,
      "placeholders": ["{name}"],
      "note": "Ends with an ellipsis (…) because it opens a dialog: keep it. Contains {name}: …",
      "translation": "Abrir {name}…"
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `format`, `version` | Must be `deckcraft-translation` and a version this build knows (now 1). A newer file is refused with a request to update DeckCraft. |
| `target.code` | A BCP 47 language code, lowercase (`pt-br`, `ja`, `zh-hans`). A code of a built-in language (`en`, `de`) is refused. |
| `target.name` | The language's own name (`Português`), shown in the language list. |
| `strings[].id` | 16 hex digits: FNV-1a 64 over the context, a zero byte and the English text. Stable while the English text is, so a translation of an older version still lines up with the strings that didn't change. Never edit it. |
| `context` | Usually empty. `@plural` and `@msg` mean something to the app; any other word tells apart two meanings of the same English text. Never edit it. |
| `source` | The English text. Never edit it. |
| `plural` | `true` for a `@plural` string: `source` and `translation` are `singular\|plural` forms. |
| `placeholders` | The `{name}` values the app fills in at run time. They must appear unchanged in the translation, in any order. |
| `note` | What the string is, and what to keep. |
| `translation` | The text in the target language. Empty means "not translated yet": the string then shows in English. |

A `@plural` translation lists the target language's own plural forms separated by `|`
(English `one|other`, Japanese one form; the number follows the language's plural rules, and an
import that has the wrong number says so). `\n`, `\t` and `\\` are line break, tab and
backslash. Any Unicode is fine.

## What import checks

Import checks the whole file first and installs nothing if anything is wrong, so there is never a
half-valid language. The problems it lists are readable and name the string (at most 25 are
listed, then a count of the rest):

- the file is UTF-8 JSON, an object with the right `format` and a `version` this build reads;
- it is at most 8 MB and 20,000 strings; at most 16 languages can be installed;
- `target.code` is well formed and not built in; `target.name` is present;
- every entry is an object with text `source` and `translation`, listed once, whose `id`,
  `context` and `source` are as the template wrote them (an edited one is refused);
- the translation has exactly the `{placeholders}` of the source, and keeps or omits the trailing
  `…` as the source does;
- plural rows have the right number of forms for the language;
- at least one string is translated.

Strings that are left empty are fine (they show in English); the report says how many of how many
are translated. The file is data: nothing in it is run, opened or fetched, and its text is only
ever shown as text.

## How it works

An installed language is turned into a craft-i18n catalog (the TSV the built-in languages use)
and looked up by the same code, so English fallback, `{placeholders}` and plurals behave as for
a built-in language. Command ids, labels returned to scripts, file names and formats are never
translated.

- **Where it is kept:** the catalog text of each installed language is saved with the app's
  settings (`DeckSettings.languages`, in the same store as the other preferences) when it is
  installed, and removed from there when the language is removed.
- **At start-up:** the app installs the saved languages again before the chosen language is
  resolved, so a saved choice of an installed language works.
- **Where it lasts only until closing:** the web app keeps its settings in memory, so a language
  imported there works until the page is closed or reloaded; import the file again. The same holds
  when the settings can't be saved, or when the installed languages together take more than 6 MB.
  The import report says so. Keep the file to install it again.

## Limits

- The template lists the strings the embedded craft-i18n catalogs have a row for. A string that is
  new in the code and in no catalog yet is not in the template until a catalog has it. A build
  without `CRAFT_I18N_DIR` has no catalogs and says so instead of writing an empty template.
- Built-in languages are translated in craft-i18n, where native speakers review them; a file
  installed here is the installer's own and is not reviewed.
