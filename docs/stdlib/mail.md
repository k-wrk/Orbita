# Transactional Email (`ob:mail`)

`ob:mail` sends transactional emails via **SMTP** (compatible with **Mailtrap**, Mailpit, Mailhog, Amazon SES SMTP, Brevo, Postmark, and Gmail), **Resend HTTP API**, `log` (local dev), and `fake` (tests) — with native rendering of Orbita `.html` templates.

## Configuration (`config.toml` + Environment Variables)

### Mailtrap Example (SMTP)

```bash
MAIL_DRIVER=smtp
MAIL_HOST=sandbox.smtp.mailtrap.io
MAIL_PORT=2525
MAIL_USER=your-mailtrap-username
MAIL_PASS=your-mailtrap-password
MAIL_ENCRYPTION=starttls
MAIL_FROM="My App <noreply@myapp.com>"
```

### Local Mailpit / Mailhog Example (Plain SMTP)

```bash
MAIL_DRIVER=smtp
MAIL_HOST=127.0.0.1
MAIL_PORT=1025
MAIL_ENCRYPTION=none
MAIL_FROM="Dev <dev@localhost>"
```

### Resend Example

```bash
MAIL_DRIVER=resend
RESEND_API_KEY=re_123456789
MAIL_FROM="My App <noreply@myapp.com>"
```

Or configure in `config.toml` under `[mail]` (env vars always take precedence):

```toml
[mail]
driver = "smtp"
host = "sandbox.smtp.mailtrap.io"
port = 2525
encryption = "starttls"
from = "My App <noreply@myapp.com>"
```

---

## Sending Emails with `.html` Templates

```html
<!-- views/emails/welcome.html -->
<h1>Welcome, {{ name }}!</h1>
<p>Your account is ready. Click below to get started:</p>
<a href="{{ verify_url }}">Verify email</a>
```

```lua
local mail = require("ob:mail")

mail.send({
    to = "alice@example.com", -- or { "alice@example.com", "bob@example.com" }
    subject = "Welcome to Orbita!",
    template = "views/emails/welcome.html",
    data = {
        name = "Alice",
        verify_url = "https://myapp.com/verify?...",
    },
    text = "Welcome to Orbita, Alice!", -- optional plain-text fallback (multipart/alternative)
})
```

---

## Testing with `mail.fake()`

```lua
local mail = require("ob:mail")

test("sends welcome email on signup", function()
    mail.fake()

    mail.send({
        to = "alice@example.com",
        subject = "Welcome!",
        html = "<p>Hello Alice</p>",
    })

    assert(mail.assert_sent("alice@example.com", "Welcome"))
    assert(#mail.sent() == 1)

    mail.restore()
end)
```
