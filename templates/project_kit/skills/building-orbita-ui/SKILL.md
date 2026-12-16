---
name: building-orbita-ui
description: Use when building or changing pages, forms, styles or client scripts in an Orbita web project. Covers paired .tyl + .html routes, forms and CSRF, updating one block without a reload, assets, icons, uploads and how to check a page.
---

# Building Orbita pages

Reference: `ob docs guides/live-blocks`, `ob docs tooling/generators`, `ob search partial`.

## Pages

- A page is a `.tyl` + `.html` pair in `src/apps/<app>/routes/`. `load(ctx)` answers GET, `action(ctx)` answers writes.
  Generate it: `ob g route <app>/<path>`.
- Every form carries `<input type="hidden" name="_csrf" value="{{ ctx.csrf_token }}">`. An `action` validates with
  `ctx:validate(rules)` and redirects after a success.
- Use `{{ value }}` (escaped). Use `{{{ raw }}}` only for markup you built yourself, and say so with the
  `ob:trusted-html` marker (`ob lint` warns otherwise).

## Updating one block without a reload

- Put `data-live="name"` on the element that changes. `GET /page?partial=name` answers with only that element.
- A form with `data-live-form="name"` plus `<script src="/_orbita/live.js" defer></script>` is sent with `fetch`, the
  block is swapped, open `<details>` stay open. The helper never sends the form twice.
- To submit from a script call `form.requestSubmit()`. Never `form.submit()`: it skips the `submit` event
  (`ob lint` reports it as W008). One fallback at most, and never a second POST.

## Assets, icons, uploads, dates

- Link files with `{{ asset('styles.css') }}`, never a hand-written `?v=` (W004).
- Icons: `ob g icon <name>` copies a Heroicons icon and a CSS class; use `<span class="icon icon-bell"></span>`.
- Uploads: `local file, refusal = ctx:upload("avatar", { max_size = "2mb", types = { "image/*" } })`; return `refusal`
  as it is when set. Show a stored image with `storage.inline(bytes)`.
- Dates: `time.format(row.created_at, "datetime", { tz = offset })` from `ob:time`; the database text is UTC.

## Look at it

- Open the page in a browser at about 1280 px and at a narrow width before you say it is done. A passing
  `ob test` does not show a page.
- Keep one design system: reuse the classes in `public/styles.css` before adding new ones.
- Finish with `ob fmt --check && ob lint && ob test`, and tell the user what you did not look at.
