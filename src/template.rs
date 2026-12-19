use anyhow::{Result, bail};

/// Compila um template HTML estilo Angular 17+ (`@if`, `@else`, `@for`, `@empty`, `{{ expr }}`,
/// `{{{ raw }}}`, `[attr]="expr"`, `:attr="expr"`, `<slot />`, `<Component [prop]="expr" />`)
/// into high-performance executable Luau code.
pub fn compile_template(source: &str) -> Result<String> {
    let mut compiler = TemplateCompiler::new(source);
    let body = compiler.compile_block(false)?;

    let mut out = String::with_capacity(body.len() + 160);
    out.push_str("local __out, __n = {}, 0\nlocal __escape = __escape\n");
    out.push_str(&body);
    out.push_str("return table.concat(__out)\n");
    Ok(out)
}

struct TemplateCompiler<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> TemplateCompiler<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn compile_block(&mut self, stop_at_brace: bool) -> Result<String> {
        let mut out = String::new();
        let mut text_buf = String::new();

        while self.pos < self.bytes.len() {
            if stop_at_brace && self.peek() == Some(b'}') {
                self.pos += 1;
                flush_text(&mut out, &mut text_buf);
                return Ok(out);
            }

            // HTML comment: <!-- ... -->
            if self.rest().starts_with("<!--")
                && let Some(end_rel) = self.rest().find("-->")
            {
                self.pos += end_rel + 3;
                continue;
            }

            // Raw interpolation: {{{ expr }}}
            if self.rest().starts_with("{{{") {
                flush_text(&mut out, &mut text_buf);
                self.pos += 3;
                let Some(end_rel) = self.rest().find("}}}") else {
                    bail!("unclosed '{{{{{{' raw interpolation at offset {}", self.pos);
                };
                let expr = self.rest()[..end_rel].trim();
                self.pos += end_rel + 3;
                out.push_str(&format!(
                    "__n += 1; __out[__n] = tostring(({expr}) or \"\")\n"
                ));
                continue;
            }

            // Escaped interpolation: {{ expr }}
            if self.rest().starts_with("{{") {
                flush_text(&mut out, &mut text_buf);
                self.pos += 2;
                let Some(end_rel) = self.rest().find("}}") else {
                    bail!("unclosed '{{{{' interpolation at offset {}", self.pos);
                };
                let expr = self.rest()[..end_rel].trim();
                self.pos += end_rel + 2;
                out.push_str(&format!("__n += 1; __out[__n] = __escape({expr})\n"));
                continue;
            }

            // Controle de fluxo Angular: @if (...) { ... } / @for (...) { ... }
            if self.rest().starts_with("@if") && self.is_directive_boundary(3) {
                flush_text(&mut out, &mut text_buf);
                self.compile_if(&mut out)?;
                continue;
            }

            if self.rest().starts_with("@for") && self.is_directive_boundary(4) {
                flush_text(&mut out, &mut text_buf);
                self.compile_for(&mut out)?;
                continue;
            }

            // <slot /> ou <slot></slot>
            if self.rest().starts_with("<slot")
                && self.is_tag_boundary(5)
                && let Some(consumed) = self.try_consume_slot()
            {
                flush_text(&mut out, &mut text_buf);
                self.pos += consumed;
                out.push_str("__n += 1; __out[__n] = tostring(children or \"\")\n");
                continue;
            }

            // Component with a capital first letter: <TaskCard [task]="task" />
            if self.peek() == Some(b'<')
                && self
                    .bytes
                    .get(self.pos + 1)
                    .is_some_and(u8::is_ascii_uppercase)
            {
                flush_text(&mut out, &mut text_buf);
                self.compile_component_tag(&mut out)?;
                continue;
            }

            // Plain HTML tag that may hold dynamic attributes [attr]="expr" ou :attr="expr"
            if self.peek() == Some(b'<')
                && self
                    .bytes
                    .get(self.pos + 1)
                    .is_some_and(u8::is_ascii_lowercase)
            {
                flush_text(&mut out, &mut text_buf);
                self.compile_html_open_tag(&mut out)?;
                continue;
            }

            let ch = self.rest().chars().next().unwrap();
            text_buf.push(ch);
            self.pos += ch.len_utf8();
        }

        if stop_at_brace {
            bail!("unexpected end of template: missing closing '}}'");
        }

        flush_text(&mut out, &mut text_buf);
        Ok(out)
    }

    fn is_directive_boundary(&self, len: usize) -> bool {
        let mut idx = self.pos + len;
        while let Some(&b) = self.bytes.get(idx) {
            if b.is_ascii_whitespace() {
                idx += 1;
            } else {
                return b == b'(';
            }
        }
        false
    }

    fn is_tag_boundary(&self, len: usize) -> bool {
        match self.bytes.get(self.pos + len) {
            Some(b) => b.is_ascii_whitespace() || *b == b'/' || *b == b'>',
            None => false,
        }
    }

    fn try_consume_slot(&self) -> Option<usize> {
        let rest = self.rest();
        if let Some(gt) = rest.find('>') {
            let tag_inner = &rest[..=gt];
            if tag_inner.ends_with("/>") {
                return Some(gt + 1);
            }
            let after = &rest[gt + 1..];
            let trimmed = after.trim_start();
            if trimmed.starts_with("</slot>") {
                let ws_len = after.len() - trimmed.len();
                return Some(gt + 1 + ws_len + "</slot>".len());
            }
        }
        None
    }

    fn read_paren_expr(&mut self) -> Result<String> {
        self.skip_ws();
        if self.peek() != Some(b'(') {
            bail!(
                "expected '(' after control-flow directive at offset {}",
                self.pos
            );
        }
        self.pos += 1;
        let start = self.pos;
        let mut depth = 1usize;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' || b == b'\'' {
                let q = b;
                self.pos += 1;
                while self.pos < self.bytes.len() {
                    if self.bytes[self.pos] == b'\\' {
                        self.pos += 2;
                        continue;
                    }
                    if self.bytes[self.pos] == q {
                        self.pos += 1;
                        break;
                    }
                    self.pos += 1;
                }
                continue;
            }
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth -= 1;
                if depth == 0 {
                    let expr = self.src[start..self.pos].trim().to_string();
                    self.pos += 1;
                    return Ok(expr);
                }
            }
            self.pos += 1;
        }
        bail!("unclosed '(' in control-flow directive")
    }

    fn expect_open_brace(&mut self) -> Result<()> {
        self.skip_ws();
        if self.peek() != Some(b'{') {
            bail!("expected '{{' to open block at offset {}", self.pos);
        }
        self.pos += 1;
        Ok(())
    }

    fn compile_if(&mut self, out: &mut String) -> Result<()> {
        self.pos += 3; // "@if"
        let cond = self.read_paren_expr()?;
        self.expect_open_brace()?;
        let then_body = self.compile_block(true)?;

        out.push_str(&format!("if ({cond}) then\n{then_body}"));

        loop {
            let saved = self.pos;
            self.skip_ws();
            if self.rest().starts_with("@else") {
                self.pos += 5;
                self.skip_ws();
                if self.rest().starts_with("if") && self.is_directive_boundary(2) {
                    self.pos += 2;
                    let elif_cond = self.read_paren_expr()?;
                    self.expect_open_brace()?;
                    let elif_body = self.compile_block(true)?;
                    out.push_str(&format!("elseif ({elif_cond}) then\n{elif_body}"));
                    continue;
                } else {
                    self.expect_open_brace()?;
                    let else_body = self.compile_block(true)?;
                    out.push_str(&format!("else\n{else_body}"));
                    break;
                }
            } else {
                self.pos = saved;
                break;
            }
        }

        out.push_str("end\n");
        Ok(())
    }

    fn compile_for(&mut self, out: &mut String) -> Result<()> {
        self.pos += 4; // "@for"
        let header = self.read_paren_expr()?;
        self.expect_open_brace()?;
        let loop_body = self.compile_block(true)?;

        // Suporta `item in list`, `item of list`, ou `idx, item in list`
        let (vars_part, list_expr) = if let Some((l, r)) = header.split_once(" in ") {
            (l.trim(), r.trim())
        } else if let Some((l, r)) = header.split_once(" of ") {
            (l.trim(), r.trim())
        } else {
            bail!("invalid @for syntax '{header}': expected 'item in list' or 'item of list'");
        };

        let (idx_var, item_var) = if let Some((i, v)) = vars_part.split_once(',') {
            (i.trim(), v.trim())
        } else {
            ("_i", vars_part)
        };

        // Checks whether an `@empty { ... }` block follows right after
        let saved = self.pos;
        self.skip_ws();
        let empty_body = if self.rest().starts_with("@empty") {
            self.pos += 6;
            self.expect_open_brace()?;
            Some(self.compile_block(true)?)
        } else {
            self.pos = saved;
            None
        };

        out.push_str(&format!("do\nlocal __list = ({list_expr}) or {{}}\n"));
        if let Some(empty) = empty_body {
            out.push_str(&format!(
                "if #__list == 0 then\n{empty}else\nfor {idx_var}, {item_var} in ipairs(__list) do\n{loop_body}end\nend\n"
            ));
        } else {
            out.push_str(&format!(
                "for {idx_var}, {item_var} in ipairs(__list) do\n{loop_body}end\n"
            ));
        }
        out.push_str("end\n");
        Ok(())
    }

    fn compile_html_open_tag(&mut self, out: &mut String) -> Result<()> {
        // Reads the whole `<tag ...>` tag, respecting quotes
        let start = self.pos;
        self.pos += 1; // '<'
        let name_start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let tag_name = &self.src[name_start..self.pos];

        let mut static_buf = format!("<{tag_name}");

        while self.pos < self.bytes.len() {
            // Spaces before the attribute or the closing
            let ws_start = self.pos;
            self.skip_ws();
            let ws = &self.src[ws_start..self.pos];

            if self.rest().starts_with("/>") {
                static_buf.push_str(ws);
                static_buf.push_str("/>");
                self.pos += 2;
                flush_text(out, &mut static_buf);
                return Ok(());
            }
            if self.peek() == Some(b'>') {
                static_buf.push('>');
                self.pos += 1;
                flush_text(out, &mut static_buf);
                return Ok(());
            }

            // `@if (...) { checked }` inside a tag is not supported: it used to be copied into the page as text, and the
            // browser dropped the attribute without a word.
            if self.rest().starts_with("@if") || self.rest().starts_with("@for") {
                bail!(
                    "'@if' and '@for' cannot sit inside the tag '<{tag_name}' (offset {}): use a dynamic attribute, \
                     e.g. :checked=\"cond\", or put the conditional around the whole tag",
                    self.pos
                );
            }

            // Evento estilo Vue: @click="toggle" ou @submit.prevent="save"
            if self.peek() == Some(b'@') {
                self.pos += 1;
                let ev_start = self.pos;
                while let Some(b) = self.peek() {
                    if b == b'=' || b.is_ascii_whitespace() || b == b'>' || b == b'/' {
                        break;
                    }
                    self.pos += 1;
                }
                let ev_full = &self.src[ev_start..self.pos];
                self.skip_ws();
                if self.peek() == Some(b'=') {
                    self.pos += 1;
                    self.skip_ws();
                    let action_name = self.read_quoted_value()?;
                    let mut parts = ev_full.split('.');
                    let ev_name = parts.next().unwrap_or(ev_full);
                    let mods: Vec<&str> = parts.collect();

                    static_buf.push_str(&format!(" data-ob-on-{ev_name}=\"{action_name}\""));
                    if !mods.is_empty() {
                        static_buf
                            .push_str(&format!(" data-ob-mod-{ev_name}=\"{}\"", mods.join(",")));
                    }
                    continue;
                }
            }

            // Dynamic attribute: :attr="expr" (or [attr]="expr")
            if self.peek() == Some(b'[') || self.peek() == Some(b':') {
                let is_bracket = self.peek() == Some(b'[');
                self.pos += 1;
                let attr_start = self.pos;
                while let Some(b) = self.peek() {
                    if is_bracket && b == b']' {
                        break;
                    }
                    if !is_bracket && (b == b'=' || b.is_ascii_whitespace() || b == b'>') {
                        break;
                    }
                    self.pos += 1;
                }
                let attr_name = &self.src[attr_start..self.pos];
                if is_bracket && self.peek() == Some(b']') {
                    self.pos += 1;
                }
                self.skip_ws();
                if self.peek() == Some(b'=') {
                    self.pos += 1;
                    self.skip_ws();
                    let expr = self.read_quoted_value()?;
                    flush_text(out, &mut static_buf);
                    out.push_str(&format!(
                        "__n += 1; __out[__n] = __attr({}, ({}))\n",
                        lua_string_literal(attr_name),
                        expr
                    ));
                    continue;
                }
            }

            // Plain static attribute: name="val" or boolean
            static_buf.push_str(ws);
            let attr_start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_whitespace() || b == b'=' || b == b'>' || b == b'/' {
                    break;
                }
                self.pos += 1;
            }
            static_buf.push_str(&self.src[attr_start..self.pos]);
            if self.pos == attr_start && self.peek() == Some(b'/') {
                // A `/` that does not start `/>` (e.g. `</b>` inside an open tag): keep it as
                // text and move on. Without this the loop never advanced (found by fuzzing).
                static_buf.push('/');
                self.pos += 1;
                continue;
            }
            // Whitespace after the name is only skipped when `=` follows. A valueless attribute
            // (`required`, `autofocus`) leaves it to the next turn of the loop, which copies it:
            // skipping it here glued `required autofocus` into `requiredautofocus`.
            let after_name = self.pos;
            self.skip_ws();
            if self.peek() != Some(b'=') {
                self.pos = after_name;
            }
            if self.peek() == Some(b'=') {
                self.pos += 1;
                static_buf.push('=');
                self.skip_ws();
                if let Some(q @ (b'"' | b'\'')) = self.peek() {
                    let val = self.read_quoted_value()?;
                    // Allows {{ expr }} interpolation inside static attributes as well
                    if val.contains("{{") {
                        static_buf.push(q as char);
                        flush_text(out, &mut static_buf);
                        let mut sub = TemplateCompiler::new(&val);
                        let sub_code = sub.compile_block(false).map_err(|e| {
                            let (line, col) = line_col(self.src, attr_start);
                            // By characters: a byte offset can fall inside a multibyte one (found by fuzzing).
                            let attr: String = self.src[attr_start..self.pos]
                                .chars()
                                .take_while(|c| *c != '=')
                                .take(24)
                                .collect();
                            anyhow::anyhow!(
                                "{e} (in the attribute '{attr}' of '<{tag_name}>', line {line}, column {col})"
                            )
                        })?;
                        out.push_str(&sub_code);
                        static_buf.push(q as char);
                    } else {
                        static_buf.push(q as char);
                        static_buf.push_str(&val);
                        static_buf.push(q as char);
                    }
                }
            }
        }

        bail!("unclosed HTML tag '<{tag_name}' starting at offset {start}")
    }

    fn compile_component_tag(&mut self, out: &mut String) -> Result<()> {
        let start = self.pos;
        self.pos += 1; // '<'
        let name_start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        let comp_name = self.src[name_start..self.pos].to_string();

        let mut props: Vec<(String, String)> = Vec::new();
        let mut self_closing = false;

        while self.pos < self.bytes.len() {
            self.skip_ws();
            if self.rest().starts_with("/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if self.peek() == Some(b'>') {
                self.pos += 1;
                break;
            }

            let is_dynamic = self.peek() == Some(b'[') || self.peek() == Some(b':');
            let is_bracket = self.peek() == Some(b'[');
            if is_dynamic {
                self.pos += 1;
            }
            let attr_start = self.pos;
            while let Some(b) = self.peek() {
                if is_bracket && b == b']' {
                    break;
                }
                if !is_bracket && (b == b'=' || b.is_ascii_whitespace() || b == b'>' || b == b'/') {
                    break;
                }
                self.pos += 1;
            }
            if self.pos == attr_start && !is_dynamic && self.peek() == Some(b'/') {
                // A `/` that does not start `/>`: skip it, or the loop never advances.
                self.pos += 1;
                continue;
            }
            let prop_name = self.src[attr_start..self.pos].to_string();
            if is_bracket && self.peek() == Some(b']') {
                self.pos += 1;
            }
            self.skip_ws();

            if self.peek() == Some(b'=') {
                self.pos += 1;
                self.skip_ws();
                let raw_val = self.read_quoted_value()?;
                if is_dynamic {
                    props.push((prop_name, format!("({raw_val})")));
                } else {
                    props.push((prop_name, lua_string_literal(&raw_val)));
                }
            } else if !prop_name.is_empty() {
                props.push((prop_name, "true".to_string()));
            }
        }

        let mut props_entries: Vec<String> = props
            .into_iter()
            .map(|(k, v)| format!("[{}] = {v}", lua_string_literal(&k)))
            .collect();

        if !self_closing {
            let close_tag = format!("</{comp_name}>");
            let Some(close_rel) = self.rest().find(&close_tag) else {
                bail!("unclosed component tag '<{comp_name}>' starting at offset {start}");
            };
            let inner_html = &self.rest()[..close_rel];
            self.pos += close_rel + close_tag.len();
            let mut inner_compiler = TemplateCompiler::new(inner_html);
            let inner_code = inner_compiler.compile_block(false)?;
            props_entries.push(format!(
                "[\"children\"] = (function() local __out, __n = {{}}, 0\n{inner_code}return table.concat(__out) end)()"
            ));
        }

        out.push_str(&format!(
            "__n += 1; __out[__n] = __render_comp({comp_name}, {{ {} }})\n",
            props_entries.join(", ")
        ));
        Ok(())
    }

    fn read_quoted_value(&mut self) -> Result<String> {
        let Some(q @ (b'"' | b'\'')) = self.peek() else {
            bail!("expected quoted attribute value at offset {}", self.pos);
        };
        self.pos += 1;
        let start = self.pos;
        while self.pos < self.bytes.len() {
            if self.bytes[self.pos] == q {
                let val = self.src[start..self.pos].to_string();
                self.pos += 1;
                return Ok(val);
            }
            self.pos += 1;
        }
        bail!("unclosed quoted attribute value")
    }
}

/// 1-based line and column of a byte offset.
fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let end = offset.min(src.len());
    let before = &src[..end];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    (line, col)
}

fn flush_text(out: &mut String, buf: &mut String) {
    if !buf.is_empty() {
        out.push_str(&format!(
            "__n += 1; __out[__n] = {}\n",
            lua_string_literal(buf)
        ));
        buf.clear();
    }
}

fn lua_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {

    /// Found by `cargo fuzz run template`: the attribute name of an error was cut at a byte offset inside a
    /// multibyte character.
    #[test]
    fn an_error_in_an_attribute_with_multibyte_text_does_not_panic() {
        let raw = base64_decode(
            "PDxwPEEAJD0neSgAc3sNCQAAAQAAAABue3Lhn4QkPHA8cOOfhCAgbmQ+Pj4+cuOfhCAgbmQ+Pj4+FhYWAAAAAAAAAEhwPHDjn4QgIG5kPnt7Pj4+ciM9J+OfhHkoAA==",
        );
        let _ = compile_template(&String::from_utf8_lossy(&raw));
        let _ = compile_template("<a \u{17d9}=\"{{ \u{17d9}\" x>");
    }

    fn base64_decode(s: &str) -> Vec<u8> {
        let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let (mut acc, mut bits) = (0u32, 0);
        for b in s.bytes().filter(|b| *b != b'=') {
            acc = (acc << 6) | table.iter().position(|t| *t == b).unwrap() as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
        out
    }

    #[test]
    fn an_error_inside_an_attribute_names_the_attribute_and_the_line() {
        let src = "<p>x</p>\n<form onsubmit=\"return confirm('{{ \"a\" }}')\">\n</form>";
        let err = compile_template(src).unwrap_err().to_string();
        assert!(
            err.contains("in the attribute 'onsubmit'") && err.contains("line 2"),
            "{err}"
        );
    }
    /// `@if (...) { checked }` inside a tag used to be copied into the page as loose text.
    #[test]
    fn a_conditional_inside_a_tag_is_an_error_that_names_the_fix() {
        let err = compile_template("<input type=\"checkbox\" @if (on) { checked } />")
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot sit inside the tag '<input'"), "{err}");
        assert!(err.contains(":checked"), "{err}");
        assert!(compile_template("<button @click=\"go\">x</button>").is_ok());
    }

    /// Fuzz-style smoke test: the compiler must return Ok/Err for any input, never panic.
    #[test]
    fn a_stray_slash_inside_an_open_tag_terminates() {
        // Found by `cargo fuzz run template`: this used to loop forever.
        let r = compile_template("<p xs{{{ raw }}}</b> i> @empty no");
        let _ = r; // either outcome is fine; it just has to return
        assert!(compile_template("<a / b>x</a>").is_ok());
        assert!(compile_template("<a /").is_err());
        // Same shape inside a component tag (second hang found by the fuzzer).
        let _ = compile_template("<p x>#{<D\u{7f} \u{17}}}</b> pty no");
        assert!(compile_template("<Card / x></Card>").is_ok());
    }

    #[test]
    fn compile_template_never_panics_on_random_input() {
        let alphabet: &[&str] = &[
            "{{", "}}", "{{{", "}}}", "@if", "@for", "@empty", "@end", "(", ")", "<", ">", "/>",
            "<slot />", ":a=\"", "\"", "'", "\\", "\n", "x", " ", "é", "\0", "<script>", "@",
        ];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..3000 {
            let mut src = String::new();
            for _ in 0..(1 + (state % 40)) {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                src.push_str(alphabet[(state >> 33) as usize % alphabet.len()]);
            }
            let _ = std::panic::catch_unwind(|| compile_template(&src))
                .unwrap_or_else(|_| panic!("compile_template panicked on {src:?}"));
        }
    }

    use super::*;

    #[test]
    fn compiles_angular_control_flow_and_bindings() {
        let tpl = r#"
<h1 [class]="active and 'on' or 'off'">{{ title }}</h1>
@for (item in items) {
  <p>{{ item }}</p>
} @empty {
  <p>Vazio</p>
}
@if (show) {
  <TaskCard [task]="current" />
} @else {
  <span>Nada</span>
}
"#;
        let lua = compile_template(tpl).unwrap();
        assert!(lua.contains("__attr(\"class\", (active and 'on' or 'off'))"));
        assert!(lua.contains("__escape(title)"));
        assert!(lua.contains("if #__list == 0 then"));
        assert!(lua.contains("for _i, item in ipairs(__list) do"));
        assert!(lua.contains("__render_comp(TaskCard, { [\"task\"] = (current) })"));
    }

    #[test]
    fn compiles_vue_style_events_and_colon_binds() {
        let tpl = r#"
<button :disabled="busy" @click="toggle">Click</button>
<form @submit.prevent="save"><input value="{{ title }}" /></form>
"#;
        let lua = compile_template(tpl).unwrap();
        assert!(lua.contains("__attr(\"disabled\", (busy))"));
        assert!(lua.contains("data-ob-on-click=\\\"toggle\\\""));
        assert!(lua.contains("data-ob-on-submit=\\\"save\\\""));
        assert!(lua.contains("data-ob-mod-submit=\\\"prevent\\\""));
        assert!(lua.contains("__escape(title)"));
    }

    #[test]
    fn a_valueless_attribute_keeps_the_space_before_the_next_one() {
        // The text between the tags is what is sent to the browser: every attribute must stay a word.
        let lua = compile_template(
            r#"<input type="email" name="email" required autofocus aria-label="Email" />
<input required aria-label="x">
<input required />
<input name = "spaced" required>"#,
        )
        .unwrap();
        assert!(
            lua.contains(r#"required autofocus aria-label=\"Email\" />"#),
            "{lua}"
        );
        assert!(
            lua.contains(r#"<input required aria-label=\"x\">"#),
            "{lua}"
        );
        assert!(lua.contains("<input required />"), "{lua}");
        assert!(lua.contains(r#"name=\"spaced\" required>"#), "{lua}");
        assert!(
            !lua.contains("requiredautofocus") && !lua.contains("requiredaria"),
            "{lua}"
        );
    }
}
