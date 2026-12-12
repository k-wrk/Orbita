# Error Responses (Problem Details, RFC 7807)

When something fails, API clients should not have to guess the shape of the error. Orbita answers
every framework-generated error for an API client with one format, [RFC 7807](https://www.rfc-editor.org/rfc/rfc7807)
`application/problem+json`:

```bash
curl -i http://127.0.0.1:3000/api/v1/nothing
```

```http
HTTP/1.1 404 Not Found
content-type: application/problem+json; charset=utf-8

{"type":"https://k-wrk.github.io/Orbita/problems/#not-found","title":"Not Found","status":404,
 "detail":"No route matches /api/v1/nothing","instance":"/api/v1/nothing"}
```

| Member | Meaning |
| :--- | :--- |
| `type` | A URI naming the kind of problem, stable per status. It links to [Problem Types](../problems/index.md). |
| `title` | The HTTP reason phrase (`Not Found`). Stable per status. |
| `status` | The HTTP status code. |
| `detail` | What happened this time. Left out when it could expose internals (see below). |
| `instance` | The request path. |
| `code` | Optional machine-readable cause, such as `rate_limited` or `csrf_token_invalid`. |
| `request_id` | The id of the request, the same as the `X-Request-Id` response header. Quote it when you report a problem and it finds the request in the logs. |

Extra members can appear (`retry_after` on a 429).

## Which requests get a problem document

A request is treated as an API call when:

1. its `Accept` header contains `application/problem+json` or `application/json`, **or**
2. `Accept` is missing or `*/*` and the path starts with `/api/`, or the request sent a JSON body.

A request whose `Accept` lists `text/html` is a browser: it keeps getting the text or error page it
always did. `Accept` decides first, so a browser that happens to visit `/api/...` still sees text.

## What is covered

404 (no route) and 405 (wrong method), 500, CSRF failures (403), failed signed URLs (403), rate
limiting (429), and request bodies that are too large (413) or too slow (408).

**500 errors never leak in production.** With `APP_ENV=production` the document has no `detail`;
the cause is in the server log only. In development `detail` carries the error message, and `kind`,
`file` and `line` are added so you can jump to the source.

## Sending your own: `ctx:problem`

Use the same format for application errors:

```lua
app:get("/api/v1/orders/:id", function(ctx)
    local order = Orders:find(ctx.params.id)
    if not order then
        return ctx:problem(404, "Order " .. ctx.params.id .. " not found", {
            code  = "order_not_found",
            order = ctx.params.id,           -- any other key becomes an extension member
        })
    end
    return ctx:json(order)
end)
```

```lua
-- validation failures: 422 with the errors the validator returned
local data, errs = ctx:validate({ name = "required|string|min:2" })
if errs then
    return ctx:problem(422, "The request body is invalid", { code = "validation_failed", errors = errs })
end
```

`ctx:problem(status, detail?, opts?)`: `opts.code` sets `code`; `opts.type` and `opts.title` replace
the defaults when you define your own problem types; everything else is added as an extension.

## Reading problems in a client

```lua
local res = http.fetch(url)
if res.status >= 400 and (res.headers["content-type"] or ""):find("problem%+json") then
    local problem = json.decode(res.body)
    print(problem.title, problem.detail, problem.code)
end
```
