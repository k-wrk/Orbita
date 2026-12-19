use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use lettre::message::{Mailbox, MultiPart, SinglePart, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use mlua::{Lua, LuaSerdeExt, Result as LuaResult, Table, Value};

use crate::runtime::stdlib::RuntimeContext;
use crate::template::compile_template;

#[derive(Clone, Debug)]
struct MailConfig {
    driver: String, // "log" | "smtp" | "resend"
    from: String,
    host: String,
    port: u16,
    username: Option<String>,
    password: Option<String>,
    encryption: String, // "starttls" | "tls" | "none"
    resend_api_key: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
struct SentEmail {
    from: String,
    to: Vec<String>,
    subject: String,
    html: Option<String>,
    text: Option<String>,
}

static FAKE_MAIL: OnceLock<Mutex<Option<Vec<SentEmail>>>> = OnceLock::new();

fn fake_mail_store() -> &'static Mutex<Option<Vec<SentEmail>>> {
    FAKE_MAIL.get_or_init(|| Mutex::new(None))
}

fn load_default_mail_config(ctx: &RuntimeContext) -> MailConfig {
    let mut cfg = MailConfig {
        driver: "log".into(),
        from: "Orbita <noreply@localhost>".into(),
        host: "127.0.0.1".into(),
        port: 1025,
        username: None,
        password: None,
        encryption: "starttls".into(),
        resend_api_key: None,
    };

    // 1. config.toml [mail]
    let cfg_path = ctx.project_dir.join("config.toml");
    if let Ok(raw) = std::fs::read_to_string(&cfg_path)
        && let Ok(val) =
            toml::from_str::<toml::Value>(&crate::config::interpolate_env_placeholders_with(
                &raw,
                &crate::config::load_dotenv_map(&ctx.project_dir),
            ))
        && let Some(m) = val.get("mail").and_then(|v| v.as_table())
    {
        if let Some(s) = m.get("driver").and_then(|v| v.as_str()) {
            cfg.driver = s.to_string();
        }
        if let Some(s) = m.get("from").and_then(|v| v.as_str()) {
            cfg.from = s.to_string();
        }
        if let Some(s) = m.get("host").and_then(|v| v.as_str()) {
            cfg.host = s.to_string();
        }
        if let Some(p) = m.get("port").and_then(|v| v.as_integer()) {
            cfg.port = p as u16;
        }
        if let Some(s) = m.get("username").and_then(|v| v.as_str()) {
            cfg.username = Some(s.to_string());
        }
        if let Some(s) = m.get("password").and_then(|v| v.as_str()) {
            cfg.password = Some(s.to_string());
        }
        if let Some(s) = m.get("encryption").and_then(|v| v.as_str()) {
            cfg.encryption = s.to_string();
        }
        if let Some(s) = m.get("resend_api_key").and_then(|v| v.as_str()) {
            cfg.resend_api_key = Some(s.to_string());
        }
    }

    // 2. Environment variable overrides
    if let Ok(v) = std::env::var("MAIL_DRIVER")
        && !v.is_empty()
    {
        cfg.driver = v;
    }
    if let Ok(v) = std::env::var("MAIL_FROM")
        && !v.is_empty()
    {
        cfg.from = v;
    }
    if let Ok(v) = std::env::var("MAIL_HOST")
        && !v.is_empty()
    {
        cfg.host = v;
    }
    if let Ok(v) = std::env::var("MAIL_PORT")
        && let Ok(p) = v.parse::<u16>()
    {
        cfg.port = p;
    }
    if let Ok(v) = std::env::var("MAIL_USER").or_else(|_| std::env::var("MAIL_USERNAME"))
        && !v.is_empty()
    {
        cfg.username = Some(v);
    }
    if let Ok(v) = std::env::var("MAIL_PASS").or_else(|_| std::env::var("MAIL_PASSWORD"))
        && !v.is_empty()
    {
        cfg.password = Some(v);
    }
    if let Ok(v) = std::env::var("MAIL_ENCRYPTION")
        && !v.is_empty()
    {
        cfg.encryption = v;
    }
    if let Ok(v) = std::env::var("RESEND_API_KEY")
        && !v.is_empty()
    {
        cfg.resend_api_key = Some(v);
    }

    cfg
}

fn render_email_template(
    lua: &Lua,
    ctx: &RuntimeContext,
    template_path: &str,
    data: Option<Table>,
) -> LuaResult<String> {
    let raw = PathBuf::from(template_path);
    if raw.is_absolute()
        || raw
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:mail template '{template_path}': path must be relative to the project directory"
        )));
    }
    let p = ctx.project_dir.join(&raw);
    if let (Ok(canon_p), Ok(canon_root)) = (p.canonicalize(), ctx.project_dir.canonicalize())
        && !canon_p.starts_with(&canon_root)
    {
        return Err(mlua::Error::RuntimeError(format!(
            "ob:mail template '{template_path}': path escapes the project directory"
        )));
    }
    ctx.permissions
        .check_read(&p)
        .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;

    let source = std::fs::read_to_string(&p).map_err(|e| {
        mlua::Error::RuntimeError(format!("ob:mail template '{template_path}': {e}"))
    })?;
    let compiled = compile_template(&source).map_err(|e| {
        mlua::Error::RuntimeError(format!("ob:mail compile '{template_path}': {e}"))
    })?;

    let env = lua.create_table()?;
    // Inherit globals via metatable
    let mt = lua.create_table()?;
    mt.set("__index", lua.globals())?;
    env.set_metatable(Some(mt));

    env.set(
        "__escape",
        lua.create_function(|_, val: Value| {
            let s = match val {
                Value::Nil => String::new(),
                Value::String(st) => st.to_str()?.to_string(),
                Value::Integer(n) => n.to_string(),
                Value::Number(n) => n.to_string(),
                Value::Boolean(b) => b.to_string(),
                other => format!("{other:?}"),
            };
            let mut out = String::with_capacity(s.len());
            for ch in s.chars() {
                match ch {
                    '&' => out.push_str("&amp;"),
                    '<' => out.push_str("&lt;"),
                    '>' => out.push_str("&gt;"),
                    '"' => out.push_str("&quot;"),
                    '\'' => out.push_str("&#39;"),
                    _ => out.push(ch),
                }
            }
            Ok(out)
        })?,
    )?;

    if let Some(d) = data {
        for pair in d.pairs::<Value, Value>() {
            let (k, v) = pair?;
            env.set(k, v)?;
        }
    }

    lua.load(&compiled)
        .set_name(format!("@mail:{template_path}"))
        .set_environment(env)
        .eval::<String>()
}

fn parse_recipients(val: Value) -> LuaResult<Vec<String>> {
    match val {
        Value::String(s) => Ok(vec![s.to_str()?.to_string()]),
        Value::Table(tbl) => {
            let mut list = Vec::new();
            for pair in tbl.sequence_values::<String>() {
                list.push(pair?);
            }
            if list.is_empty() {
                return Err(mlua::Error::RuntimeError(
                    "ob:mail: 'to' list cannot be empty".into(),
                ));
            }
            Ok(list)
        }
        _ => Err(mlua::Error::RuntimeError(
            "ob:mail: 'to' must be an email string or list of email strings".into(),
        )),
    }
}

async fn send_via_smtp(
    cfg: &MailConfig,
    email: &SentEmail,
    reply_to: Option<&str>,
) -> Result<(), String> {
    let from_mb: Mailbox = email
        .from
        .parse()
        .map_err(|e| format!("invalid 'from' address '{}': {e}", email.from))?;

    let mut builder = Message::builder().from(from_mb).subject(&email.subject);
    if let Some(rt) = reply_to {
        let rt_mb: Mailbox = rt
            .parse()
            .map_err(|e| format!("invalid 'reply_to' address '{rt}': {e}"))?;
        builder = builder.reply_to(rt_mb);
    }
    for recip in &email.to {
        let mb: Mailbox = recip
            .parse()
            .map_err(|e| format!("invalid 'to' address '{recip}': {e}"))?;
        builder = builder.to(mb);
    }

    let message = match (&email.html, &email.text) {
        (Some(html), Some(text)) => builder
            .multipart(
                MultiPart::alternative()
                    .singlepart(
                        SinglePart::builder()
                            .header(ContentType::TEXT_PLAIN)
                            .body(text.clone()),
                    )
                    .singlepart(
                        SinglePart::builder()
                            .header(ContentType::TEXT_HTML)
                            .body(html.clone()),
                    ),
            )
            .map_err(|e| format!("build email: {e}"))?,
        (Some(html), None) => builder
            .header(ContentType::TEXT_HTML)
            .body(html.clone())
            .map_err(|e| format!("build email: {e}"))?,
        (None, Some(text)) => builder
            .header(ContentType::TEXT_PLAIN)
            .body(text.clone())
            .map_err(|e| format!("build email: {e}"))?,
        (None, None) => builder
            .header(ContentType::TEXT_PLAIN)
            .body(String::new())
            .map_err(|e| format!("build email: {e}"))?,
    };

    let mut transport_builder = match cfg.encryption.to_ascii_lowercase().as_str() {
        "none" | "plain" => {
            AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&cfg.host).port(cfg.port)
        }
        "tls" | "smtps" => AsyncSmtpTransport::<Tokio1Executor>::relay(&cfg.host)
            .map_err(|e| format!("smtp relay '{}': {e}", cfg.host))?
            .port(cfg.port),
        _ => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&cfg.host)
            .map_err(|e| format!("smtp starttls '{}': {e}", cfg.host))?
            .port(cfg.port),
    };

    if let (Some(u), Some(p)) = (&cfg.username, &cfg.password) {
        transport_builder = transport_builder.credentials(Credentials::new(u.clone(), p.clone()));
    }

    let mailer = transport_builder
        .timeout(Some(std::time::Duration::from_secs(30)))
        .build();
    mailer
        .send(message)
        .await
        .map_err(|e| format!("smtp send failed: {e}"))?;
    Ok(())
}

async fn send_via_resend(
    http: &reqwest::Client,
    cfg: &MailConfig,
    email: &SentEmail,
    reply_to: Option<&str>,
) -> Result<(), String> {
    let api_key = cfg
        .resend_api_key
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ob:mail resend: missing RESEND_API_KEY".to_string())?;

    let mut payload = serde_json::Map::new();
    payload.insert("from".into(), serde_json::Value::String(email.from.clone()));
    payload.insert("to".into(), serde_json::to_value(&email.to).unwrap());
    payload.insert(
        "subject".into(),
        serde_json::Value::String(email.subject.clone()),
    );
    if let Some(ref html) = email.html {
        payload.insert("html".into(), serde_json::Value::String(html.clone()));
    }
    if let Some(ref text) = email.text {
        payload.insert("text".into(), serde_json::Value::String(text.clone()));
    }
    if let Some(rt) = reply_to {
        payload.insert("reply_to".into(), serde_json::Value::String(rt.to_string()));
    }

    let resp = http
        .post("https://api.resend.com/emails")
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Content-Type", "application/json")
        .body(serde_json::Value::Object(payload).to_string())
        .send()
        .await
        .map_err(|e| format!("resend request failed: {e}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("resend API error ({status}): {body}"));
    }
    Ok(())
}

pub fn build_mail_module(lua: &Lua, ctx: RuntimeContext) -> LuaResult<Table> {
    let cfg = Arc::new(RwLock::new(load_default_mail_config(&ctx)));
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let t = lua.create_table()?;

    // mail.configure(tbl)
    {
        let cfg_c = cfg.clone();
        t.set(
            "configure",
            lua.create_function(move |_, opts: Table| {
                let mut guard = cfg_c.write().unwrap();
                if let Ok(v) = opts.get::<String>("driver") {
                    guard.driver = v;
                }
                if let Ok(v) = opts.get::<String>("from") {
                    guard.from = v;
                }
                if let Ok(v) = opts.get::<String>("host") {
                    guard.host = v;
                }
                if let Ok(v) = opts.get::<u16>("port") {
                    guard.port = v;
                }
                if let Ok(v) = opts.get::<String>("username") {
                    guard.username = Some(v);
                }
                if let Ok(v) = opts.get::<String>("password") {
                    guard.password = Some(v);
                }
                if let Ok(v) = opts.get::<String>("encryption") {
                    guard.encryption = v;
                }
                if let Ok(v) = opts.get::<String>("resend_api_key") {
                    guard.resend_api_key = Some(v);
                }
                Ok(true)
            })?,
        )?;
    }

    // mail.render(template_path, data?) -> html_string
    {
        let ctx_c = ctx.clone();
        t.set(
            "render",
            lua.create_function(move |lua, (template_path, data): (String, Option<Table>)| {
                render_email_template(lua, &ctx_c, &template_path, data)
            })?,
        )?;
    }

    // mail.send(msg_tbl) -> true
    {
        let cfg_c = cfg.clone();
        let ctx_c = ctx.clone();
        let http_c = http.clone();
        t.set(
            "send",
            lua.create_async_function(move |lua, msg: Table| {
                let cfg_c = cfg_c.clone();
                let ctx_c = ctx_c.clone();
                let http_c = http_c.clone();
                async move {
                    let conf = cfg_c.read().unwrap().clone();
                    let to = parse_recipients(msg.get::<Value>("to")?)?;
                    let from = msg
                        .get::<String>("from")
                        .unwrap_or_else(|_| conf.from.clone());
                    let reply_to = msg.get::<String>("reply_to").ok();
                    let subject = msg.get::<String>("subject").map_err(|_| {
                        mlua::Error::RuntimeError("ob:mail: missing 'subject'".into())
                    })?;

                    let html = if let Ok(tpl) = msg.get::<String>("template") {
                        let data = msg.get::<Table>("data").ok();
                        Some(render_email_template(&lua, &ctx_c, &tpl, data)?)
                    } else {
                        msg.get::<String>("html").ok()
                    };
                    let text = msg.get::<String>("text").ok();

                    let email = SentEmail {
                        from,
                        to,
                        subject,
                        html,
                        text,
                    };

                    // Fake mode override
                    if let Ok(mut guard) = fake_mail_store().lock()
                        && let Some(sent) = guard.as_mut()
                    {
                        sent.push(email);
                        return Ok(true);
                    }

                    match conf.driver.to_ascii_lowercase().as_str() {
                        "smtp" => {
                            let host_port = format!("{}:{}", conf.host, conf.port);
                            ctx_c
                                .permissions
                                .check_net(&host_port)
                                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                            send_via_smtp(&conf, &email, reply_to.as_deref())
                                .await
                                .map_err(mlua::Error::RuntimeError)?;
                        }
                        "resend" => {
                            ctx_c
                                .permissions
                                .check_net("api.resend.com")
                                .map_err(|e| mlua::Error::RuntimeError(e.to_string()))?;
                            send_via_resend(&http_c, &conf, &email, reply_to.as_deref())
                                .await
                                .map_err(mlua::Error::RuntimeError)?;
                        }
                        _ => {
                            println!(
                                "[ob:mail:log] from={} to={} subject={:?}",
                                email.from,
                                email.to.join(","),
                                email.subject
                            );
                        }
                    }
                    Ok(true)
                }
            })?,
        )?;
    }

    // mail.fake() / mail.restore() / mail.sent() / mail.assert_sent(to, subject?)
    t.set(
        "fake",
        lua.create_function(|_, ()| {
            let mut g = fake_mail_store().lock().unwrap();
            *g = Some(Vec::new());
            Ok(true)
        })?,
    )?;

    t.set(
        "restore",
        lua.create_function(|_, ()| {
            let mut g = fake_mail_store().lock().unwrap();
            *g = None;
            Ok(true)
        })?,
    )?;

    t.set(
        "sent",
        lua.create_function(|lua, ()| {
            let g = fake_mail_store().lock().unwrap();
            let out = lua.create_table()?;
            if let Some(list) = g.as_ref() {
                for (i, item) in list.iter().enumerate() {
                    out.set(i + 1, lua.to_value(item)?)?;
                }
            }
            Ok(out)
        })?,
    )?;

    t.set(
        "assert_sent",
        lua.create_function(|_, (to_addr, subject_opt): (String, Option<String>)| {
            let g = fake_mail_store().lock().unwrap();
            let Some(list) = g.as_ref() else {
                return Err(mlua::Error::RuntimeError(
                    "mail.assert_sent: call mail.fake() first".into(),
                ));
            };
            let matched = list.iter().any(|m| {
                let to_ok = m.to.iter().any(|r| r == &to_addr || r.contains(&to_addr));
                let subj_ok = match &subject_opt {
                    Some(s) => m.subject.contains(s.as_str()),
                    None => true,
                };
                to_ok && subj_ok
            });
            if !matched {
                return Err(mlua::Error::RuntimeError(format!(
                    "mail.assert_sent: no email found for '{to_addr}'"
                )));
            }
            Ok(true)
        })?,
    )?;

    Ok(t)
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;

    /// `from = "${MAIL_FROM:noreply@orbita.local}"` used to reach the log driver as the literal text, while
    /// `ob config show` printed the expanded value.
    #[test]
    fn config_placeholders_are_expanded_in_the_mail_section() {
        let dir = std::env::temp_dir().join(format!("ob-mail-ph-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[mail]\nfrom = \"${OB_TEST_MAIL_FROM_UNSET:hello@example.test}\"\n",
        )
        .unwrap();
        let ctx = RuntimeContext {
            project_dir: dir.clone(),
            permissions: std::sync::Arc::new(crate::runtime::Permissions::allow_all()),
            embedded_files: None,
            script_args: std::sync::Arc::new(Vec::new()),
        };
        let cfg = load_default_mail_config(&ctx);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(cfg.from, "hello@example.test");
    }
}
