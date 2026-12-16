# ob:time

Format and relative dates for the text a database returns, in the reader's language and time zone.

```lua
local time = require("ob:time")

-- The database gives UTC text: "2026-12-16 01:30:00"
local created = post.created_at

time.format(created)                              --> "Dec 16, 2026"        (locale "date" pattern)
time.format(created, "datetime")                  --> "Dec 16, 2026 01:30"
time.format(created, "%A, %e %B %Y %H:%M")        --> "Wednesday, 16 December 2026 01:30"
time.format(created, "%d/%m %H:%M", { tz = "-03:00" })  --> "15/12 22:30"   (the date moves back a day)
time.relative(created)                            --> "5 min ago", "in 2 h", or the date after a week
```

## Values

A value is a unix time in seconds, or text in one of these forms (anything else gives `nil`, never an error):

| Text | Read as |
|---|---|
| `2026-12-16 10:30:00` | UTC: the form a database returns |
| `2026-12-16` | midnight UTC |
| `2026-12-16T10:30:00Z`, `…T07:30:00-03:00`, `…T10:30:00.250Z` | ISO 8601 with its offset |

## Functions

| Function | Does |
|---|---|
| `time.format(value, pattern?, opts?)` | Text for `value`. `pattern` is `"date"` or `"datetime"` (the locale's own) or tokens; none means `"date"`. `nil` when `value` is not a date |
| `time.relative(value, opts?)` | "5 min ago", "in 2 h", "3 d ago"; a week or more away it is the locale's `date` pattern. `opts.now` fixes the clock (useful in tests and cached pages) |
| `time.parse(value)` | Unix seconds, or `nil` |
| `time.now()` | Unix seconds |
| `time.set_locale(name)`, `time.set_timezone(offset)` | The defaults for the rest of the process |

`opts` is `{ locale = "pt-BR", tz = "-03:00" }`. The locale defaults to `[app] locale`; the zone to UTC.

Tokens: `%Y` year, `%m` month, `%d` day (two digits), `%e` day, `%H` hour (24), `%I` hour (12), `%M` minute, `%S` second,
`%p` AM/PM, `%B` month name, `%b` short month, `%A` weekday, `%a` short weekday, `%z` offset, `%%` a percent sign.

## Languages

Names and words come from the `[time]` table of `locales/<locale>.toml`, the same catalogue `ob:i18n` reads.
English is built in; `ob init` copies `pt-BR.toml` with its `[time]` table, and you can add any language by
copying the keys of `en.toml`: `months`, `months_short`, `days`, `days_short`, `am`, `pm`, `now`, `ago_minutes`,
`ago_hours`, `ago_days`, `in_minutes`, `in_hours`, `in_days` (`:n` is the number), `date` and `datetime`.

## Time zones

A zone is a fixed offset such as `-03:00`, `+0530`, `-03` or `UTC`. **Daylight-saving time is the app's job:** pick
the offset that applies at that date (for example from the reader's browser, `new Date().getTimezoneOffset()`).
A common pattern is to keep the offset in a cookie and pass it on each call:

```lua
local tz = ctx:cookie("tz") or "UTC"
local when = time.format(post.created_at, "datetime", { tz = tz })
```

A name such as `America/Sao_Paulo` is an error that says to use an offset. Bundling the time-zone database made
the release binary 1.2 MB larger (24.2 MB to 25.5 MB), over the 1 MB the project allows for it, so names are not
supported.
