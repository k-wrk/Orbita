# Pages that update

A screen that changes one region without a reload needs three things: a way to ask the server for just that
region, a form that sends with `fetch`, and a swap that does not lose the reader's place. Orbita ships all three.

`ob init --web` writes a working example at `/live` (`routes/live.tyl` and `live.html`): copy it.

## Mark the block

Put `data-live="name"` on the element that changes. The name is the block's name on that page.

```html
<div data-live="feed">
  <p>{{ count }} items</p>
  <ul>…</ul>
</div>
```

## Ask for one block

`GET /page?partial=feed` answers with the `data-live="feed"` element alone: no layout, `Cache-Control: no-store`.
A page with no such block answers 404, never the whole page.

From code, `ctx:render_partial("feed")` is the same thing: the handler renders the page as usual and the answer is
cut down to that block.

```lua
return {
    load = function(ctx)
        if ctx.query.fragment then ctx:render_partial("feed") end
        return { items = Item:all() }
    end,
}
```

## Send a form without a reload

```html
<form method="post" action="/items" data-live-form="feed">
  <input type="hidden" name="_csrf" value="{{ ctx.csrf_token }}">
  <input name="title"><button>Add</button>
  <p data-live-error hidden>Could not save. Try again.</p>
</form>
<script src="/_orbita/live.js" defer></script>
```

`/_orbita/live.js` is part of the binary, so it updates with `ob` and a project carries no copy. It:

- sends the form with `fetch` (a `GET` form adds `?partial=` itself); after a `POST` that redirects, it asks the
  new address for the block;
- replaces the `data-live` element with the one in the answer and keeps every `<details>` that was open;
- **never submits a second time.** If the request fails it shows the `data-live-error` element and leaves the page
  as it is. A native fallback would post twice;
- treats `form.requestSubmit()` like a click on the button, so scripts can trigger it. Do not call
  `form.submit()`: it skips the `submit` event.

Events: `orbita:live` fires on the new block after a swap, `orbita:live-error` on the form after a failure. The
form gets the class `is-busy` while it is in flight, and a second submit during that time is ignored.
