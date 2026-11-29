use thiserror::Error;

#[derive(Debug, Error)]
pub enum LuaxError {
    #[error(".luax syntax error at offset {pos}: {message}")]
    Syntax { pos: usize, message: String },
}

/// Transpila código `.luax` / `.tylx` (JSX embutido em Lua/TypeLua) para Lua/Luau válido.
///
/// Exemplo:
/// ```lua
/// local function Card(props)
///     return <div class="card"><h1>{props.title}</h1></div>
/// end
/// ```
/// Vira:
/// ```lua
/// local function Card(props)
///     return orb_jsx("div", { ["class"] = "card" }, { orb_jsx("h1", {}, { props.title }) })
/// end
/// ```
pub fn transpile_luax(source: &str) -> Result<String, LuaxError> {
    let mut parser = LuaxParser::new(source);
    parser.transpile_all()
}

/// Verifica se o caminho usa extensão `.luax` ou `.tylx`.
pub fn is_luax_extension(path: &str) -> bool {
    path.ends_with(".luax") || path.ends_with(".tylx")
}

struct LuaxParser<'a> {
    src: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> LuaxParser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            bytes: src.as_bytes(),
            pos: 0,
        }
    }

    fn transpile_all(&mut self) -> Result<String, LuaxError> {
        let mut out = String::with_capacity(self.src.len() + 64);

        while self.pos < self.bytes.len() {
            // Comentários Lua: --[[ ... ]] ou -- ...
            if self.starts_with("--") {
                self.copy_lua_comment(&mut out);
                continue;
            }

            // Strings Lua: "...", '...', [[...]]
            if self.peek() == Some(b'"') || self.peek() == Some(b'\'') {
                self.copy_quoted_string(&mut out);
                continue;
            }
            if self.starts_with("[[") {
                self.copy_long_string(&mut out);
                continue;
            }

            // Detecta início de elemento JSX: `<Tag...` ou `<>` em posição de expressão
            if self.peek() == Some(b'<') && self.looks_like_jsx_start(&out) {
                let expr = self.parse_jsx_element()?;
                out.push_str(&expr);
                continue;
            }

            let ch = self.next_char().unwrap();
            out.push(ch);
        }

        Ok(out)
    }

    /// Heurística segura para distinguir `<div ...>` / `<>` de operadores de comparação `a < b`.
    fn looks_like_jsx_start(&self, out_so_far: &str) -> bool {
        // Verifica o que vem depois de `<`
        let next = self.bytes.get(self.pos + 1).copied();
        let valid_after_lt = match next {
            Some(b'>') => true, // Fragmento <>
            Some(b) if b.is_ascii_alphabetic() => true,
            _ => false,
        };
        if !valid_after_lt {
            return false;
        }

        // Verifica o último token significativo antes de `<`
        let trimmed = out_so_far.trim_end();
        if trimmed.is_empty() {
            return true;
        }

        let last_byte = *trimmed.as_bytes().last().unwrap();
        if matches!(last_byte, b'=' | b'(' | b',' | b'{' | b'[' | b';' | b':') {
            return true;
        }

        // Palavras-chave Lua que podem preceder uma expressão
        let last_word: String = trimmed
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .chars()
            .rev()
            .collect();

        matches!(
            last_word.as_str(),
            "return" | "and" | "or" | "not" | "then" | "else" | "do"
        )
    }

    fn parse_jsx_element(&mut self) -> Result<String, LuaxError> {
        let start_pos = self.pos;
        self.expect_byte(b'<')?;

        // Fragmento: <> ... </>
        if self.peek() == Some(b'>') {
            self.pos += 1;
            let children = self.parse_jsx_children("")?;
            return Ok(format!("ob_jsx(\"\", {{}}, {{ {children} }})"));
        }

        let tag = self.parse_tag_name()?;
        let is_component = tag
            .chars()
            .next()
            .map(|c| c.is_ascii_uppercase())
            .unwrap_or(false);

        let tag_expr = if is_component {
            tag.clone()
        } else {
            format!("\"{tag}\"")
        };

        // Atributos
        let mut props = Vec::new();
        loop {
            self.skip_ws();
            if self.starts_with("/>") {
                self.pos += 2;
                let props_lua = if props.is_empty() {
                    "{}".to_string()
                } else {
                    format!("{{ {} }}", props.join(", "))
                };
                return Ok(format!("ob_jsx({tag_expr}, {props_lua}, {{}})"));
            }
            if self.peek() == Some(b'>') {
                self.pos += 1;
                break;
            }
            if self.pos >= self.bytes.len() {
                return Err(LuaxError::Syntax {
                    pos: start_pos,
                    message: format!("tag '<{tag}>' não foi fechada"),
                });
            }

            let attr_name = self.parse_attr_name()?;
            self.skip_ws();
            let attr_val = if self.peek() == Some(b'=') {
                self.pos += 1;
                self.skip_ws();
                match self.peek() {
                    Some(b'"') | Some(b'\'') => self.read_quoted_string_literal()?,
                    Some(b'{') => self.parse_braced_expression()?,
                    _ => {
                        return Err(LuaxError::Syntax {
                            pos: self.pos,
                            message: format!(
                                "esperava string ou '{{expr}}' para atributo '{attr_name}'"
                            ),
                        });
                    }
                }
            } else {
                "true".to_string()
            };

            props.push(format!("[\"{attr_name}\"] = {attr_val}"));
        }

        let children = self.parse_jsx_children(&tag)?;
        let props_lua = if props.is_empty() {
            "{}".to_string()
        } else {
            format!("{{ {} }}", props.join(", "))
        };
        let children_lua = if children.is_empty() {
            "{}".to_string()
        } else {
            format!("{{ {children} }}")
        };
        Ok(format!("ob_jsx({tag_expr}, {props_lua}, {children_lua})"))
    }

    fn parse_jsx_children(&mut self, closing_tag: &str) -> Result<String, LuaxError> {
        let mut items = Vec::new();
        let mut text_buf = String::new();

        while self.pos < self.bytes.len() {
            if self.starts_with("</") {
                self.flush_text(&mut text_buf, &mut items);
                self.pos += 2;
                let found_tag = if closing_tag.is_empty() {
                    String::new()
                } else {
                    self.parse_tag_name()?
                };
                self.skip_ws();
                self.expect_byte(b'>')?;
                if found_tag != closing_tag {
                    return Err(LuaxError::Syntax {
                        pos: self.pos,
                        message: format!(
                            "tag de fechamento '</{found_tag}>' não corresponde a '<{closing_tag}>'"
                        ),
                    });
                }
                return Ok(items.join(", "));
            }

            if self.peek() == Some(b'<') {
                self.flush_text(&mut text_buf, &mut items);
                let child = self.parse_jsx_element()?;
                items.push(child);
                continue;
            }

            if self.peek() == Some(b'{') {
                self.flush_text(&mut text_buf, &mut items);
                let expr = self.parse_braced_expression()?;
                if !expr.trim().is_empty() {
                    items.push(expr);
                }
                continue;
            }

            let ch = self.next_char().unwrap();
            text_buf.push(ch);
        }

        Err(LuaxError::Syntax {
            pos: self.pos,
            message: format!("esperava tag de fechamento '</{closing_tag}>'"),
        })
    }

    fn flush_text(&self, buf: &mut String, items: &mut Vec<String>) {
        if buf.is_empty() {
            return;
        }
        // Normaliza quebras de linha puramente de indentação entre tags
        let collapsed = if buf.contains('\n') && buf.trim().is_empty() {
            String::new()
        } else {
            buf.replace('\r', "")
        };
        buf.clear();
        if !collapsed.is_empty() {
            items.push(lua_string_literal(&collapsed));
        }
    }

    fn parse_braced_expression(&mut self) -> Result<String, LuaxError> {
        let start = self.pos;
        self.expect_byte(b'{')?;
        let mut depth = 1usize;
        let mut raw = String::new();

        while self.pos < self.bytes.len() && depth > 0 {
            if self.peek() == Some(b'"') || self.peek() == Some(b'\'') {
                self.copy_quoted_string(&mut raw);
                continue;
            }
            if self.starts_with("--") {
                self.copy_lua_comment(&mut raw);
                continue;
            }
            match self.peek() {
                Some(b'{') => {
                    depth += 1;
                    raw.push('{');
                    self.pos += 1;
                }
                Some(b'}') => {
                    depth -= 1;
                    self.pos += 1;
                    if depth > 0 {
                        raw.push('}');
                    }
                }
                Some(b'<') if self.looks_like_jsx_start(&raw) => {
                    let nested = self.parse_jsx_element()?;
                    raw.push_str(&nested);
                }
                _ => {
                    if let Some(ch) = self.next_char() {
                        raw.push(ch);
                    }
                }
            }
        }

        if depth != 0 {
            return Err(LuaxError::Syntax {
                pos: start,
                message: "bloco '{...}' não fechado dentro de JSX".to_string(),
            });
        }

        Ok(raw.trim().to_string())
    }

    fn parse_tag_name(&mut self) -> Result<String, LuaxError> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(LuaxError::Syntax {
                pos: start,
                message: "nome de tag inválido".to_string(),
            });
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_attr_name(&mut self) -> Result<String, LuaxError> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':') {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(LuaxError::Syntax {
                pos: start,
                message: "nome de atributo inválido".to_string(),
            });
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn read_quoted_string_literal(&mut self) -> Result<String, LuaxError> {
        let mut s = String::new();
        self.copy_quoted_string(&mut s);
        Ok(s)
    }

    fn copy_quoted_string(&mut self, out: &mut String) {
        let Some(quote) = self.peek() else {
            return;
        };
        out.push(quote as char);
        self.pos += 1;
        while let Some(ch) = self.next_char() {
            out.push(ch);
            if ch == '\\' {
                if let Some(esc) = self.next_char() {
                    out.push(esc);
                }
            } else if ch as u8 == quote {
                break;
            }
        }
    }

    fn copy_long_string(&mut self, out: &mut String) {
        out.push_str("[[");
        self.pos += 2;
        while self.pos < self.bytes.len() {
            if self.starts_with("]]") {
                out.push_str("]]");
                self.pos += 2;
                break;
            }
            if let Some(ch) = self.next_char() {
                out.push(ch);
            }
        }
    }

    fn copy_lua_comment(&mut self, out: &mut String) {
        if self.starts_with("--[[") {
            out.push_str("--[[");
            self.pos += 4;
            while self.pos < self.bytes.len() {
                if self.starts_with("]]") {
                    out.push_str("]]");
                    self.pos += 2;
                    break;
                }
                if let Some(ch) = self.next_char() {
                    out.push(ch);
                }
            }
        } else {
            while let Some(ch) = self.next_char() {
                out.push(ch);
                if ch == '\n' {
                    break;
                }
            }
        }
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), LuaxError> {
        if self.peek() == Some(expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(LuaxError::Syntax {
                pos: self.pos,
                message: format!("esperava '{}'", expected as char),
            })
        }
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

    fn starts_with(&self, prefix: &str) -> bool {
        self.src[self.pos..].starts_with(prefix)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.src[self.pos..].chars().next()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }
}

fn lua_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transpiles_simple_jsx_and_preserves_comparisons() {
        let src = r#"
local x = 1 < 2
local view = <div class="hero" disabled><h1>Olá {name}</h1><br /></div>
return view
"#;
        let out = transpile_luax(src).unwrap();
        assert!(out.contains("local x = 1 < 2"));
        assert!(out.contains(r#"ob_jsx("div", { ["class"] = "hero", ["disabled"] = true }"#));
        assert!(out.contains(r#"ob_jsx("h1", {}, { "Olá ", name })"#));
        assert!(out.contains(r#"ob_jsx("br", {}, {})"#));
    }

    #[test]
    fn transpiles_component_and_fragment() {
        let src = r#"
local function App()
    return <><Card title={myTitle} /></>
end
"#;
        let out = transpile_luax(src).unwrap();
        assert!(out.contains(r#"ob_jsx("", {}, { ob_jsx(Card, { ["title"] = myTitle }, {}) })"#));
    }
}
