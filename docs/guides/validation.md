# Validation

`ctx:validate(rules, messages?)` checks the request input (JSON body, form or query string) against a table of rules
and returns `data, errs, codes`:

```lua
local data, errs, codes = ctx:validate({
    title = "required|min:3|max:120",
    seats = "required|integer|min_value:1|max_value:500",
    starts = "date",
    ends = "date|after:starts",
})
if errs then
    return ctx:problem(422, "The request body is invalid", { code = "validation_failed", errors = errs, codes = codes })
end
```

- `data` holds only the fields that have a rule, or `nil` when something failed.
- `errs` maps each failed field to **one message** (the first rule that failed).
- `codes` maps each failed field to **the name of the rule that failed** (`min`, `pattern`, `required_if`, ...), so a
  client can react without parsing text. The generated routes put both in the `422` problem document as
  `errors` and `codes`.

A rule string is `rule|rule:argument|...`. A field with no value skips every rule except `required` and `required_if`.

## Rules

| Rule | Passes when |
| :--- | :--- |
| `required` | the value is present and not empty |
| `required_if:other,value` | the field is present whenever `other` equals `value` |
| `min:N`, `max:N` | the text has at least / at most `N` characters |
| `min_value:N`, `max_value:N` | the **number** is at least / at most `N` (`100` is above `20`) |
| `number`, `integer` | the value is a number / a whole number |
| `boolean` | `true`, `false`, `1` or `0` |
| `in:a,b,c` | the value is one of the list |
| `email` | the value looks like an email address |
| `url` | an `http://` or `https://` URL with a host |
| `uuid` | a UUID (`8-4-4-4-12` hexadecimal) |
| `date` | `YYYY-MM-DD`, and the day exists |
| `datetime` | a date, `T` or a space, `HH:MM[:SS[.fraction]]` and an optional `Z` or `±HH:MM` |
| `slug` | lowercase letters and digits separated by single hyphens |
| `phone` | an optional `+`, then 7 to 15 digits with spaces, dots, dashes or parentheses |
| `pattern:regex` | the **whole** value matches the regular expression |
| `same:other` | the value equals the field `other` (a password confirmation) |
| `after:other` | the date or datetime is later than the field `other`; compared as ISO 8601 text, so write both the same way |

A rule name that is not in this table is ignored.

### Patterns

`pattern` uses the Rust [`regex`](https://docs.rs/regex) syntax. The engine has no backtracking, so a hostile pattern
cannot hang the server, and it has **no lookahead and no backreference**. The pattern must match the whole value.
A `|` separates rules, so a bar inside a pattern is written `\|`:

```lua
color = "pattern:red\\|green\\|blue"   -- in a Lua string the backslash is doubled
```

An invalid pattern raises an error the first time the rule runs.

## Typed values

A field whose rules imply a type comes back as that type: `integer` and `number` give a number, `boolean` gives a
boolean. Every other field stays text.

```lua
local data = ctx:validate({ qty = "integer", open = "boolean", note = "max:200" })
data.qty   -- 40, not "40"
data.open  -- true
data.note  -- "text"
```

Luau numbers are doubles: an integer above 2^53 loses precision.

## Messages

The text of a failed rule is looked up in this order:

1. the `messages` table you pass as the second argument: `ctx:validate(rules, { title = { min = "Too short" } })`;
2. the project's locale, `validation.fields.<field>.<rule>` in `locales/<locale>.toml`;
3. the locale's `validation.<rule>`;
4. the built-in English text.

`:field`, `:min`, `:max`, `:other`, `:value` and `:values` are replaced. `ob g locale pt-BR` publishes the Portuguese
texts, which cover every rule.

## In `resources/<name>.toml`

The same rules are fields of the resource file; `ob resource apply` writes them into `routes.generated.tyl`. See
[Resources](../tooling/resources.md#validation-options).
