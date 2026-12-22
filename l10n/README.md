# Translations

As in Spark Commander: `en.json` is the source (each key's English `message` and a
`description` for translators), the others hold only `message`. English is every
language's fallback. `locales.json` lists the languages with their own names.

```rust
use sm_core::t;
t!("calendar.today")                         // "Today"
t!("mail.moved", count = n, folder = name)   // "{count, plural, one {# mail} other {# mails}} moved to {folder}"
```

- Keys: `area.element[.purpose]`, lowercase, words joined by `_`; the area is the
  module or dialog (`mail`, `calendar`, `contacts`, `composer`, `settings`, `account`, …).
  A new meaning gets a new key.
- Whole sentences with named placeholders, never glued pieces. Counts are plurals.
- ICU: a literal `{` or `}` is `'{'`; `''` is an apostrophe.
- Not translated: logs, servers' own error texts (`{reason}`), product and protocol
  names, the sample accounts' mail.
- Hungarian speaks to the user informally (te), as Spark Commander does.

`cargo test -p sm-core l10n` checks that every `t!("…")` has its English and that
each translation has English's placeholders.
