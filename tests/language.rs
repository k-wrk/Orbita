//! Everything a developer reads is English: messages, comments, the scaffolds.
//!
//! Orbita is a tool people adopt across languages. Its own output and source are English, and the
//! language of an *application* is the app's choice (`[app] locale`, `ob g locale`). This test
//! keeps Portuguese from creeping back in.
//!
//! Two rules, applied to `src/`, `templates/` and `build.rs`:
//!
//! 1. no accented letter, except inside test code (UTF-8 fixtures) and in the Portuguese
//!    catalogue `templates/locales/pt-BR.toml`;
//! 2. no comment containing a word that only Portuguese has (`para`, `não`, `uma`, ...).
//!
//! A line mentioning `pt-BR` is exempt: examples of the Portuguese locale are legitimate.

use std::fs;
use std::path::{Path, PathBuf};

const ACCENTS: &str = "áàâãéêíóôõúçÁÀÂÃÉÊÍÓÔÕÚÇ";

/// Words that are Portuguese and never English, matched whole in comments.
const PORTUGUESE: &[&str] = &[
    "para",
    "não",
    "uma",
    "das",
    "pelo",
    "pela",
    "pelos",
    "também",
    "apenas",
    "mesmo",
    "ainda",
    "cada",
    "sem",
    "caso",
    "deve",
    "entre",
    "sobre",
    "quando",
    "como",
    "onde",
    "então",
    "porque",
    "depois",
    "antes",
    "usando",
    "arquivo",
    "arquivos",
    "erro",
    "gera",
    "retorna",
    "executa",
    "converte",
    "operadores",
    "inicializa",
    "inicia",
    "salva",
    "registra",
    "fechamento",
    "gerenciador",
    "faz",
    "filhos",
    "prazo",
    "formato",
    "embutido",
    "retornou",
    "comum",
    "ordenado",
    "indefinidamente",
    "cria",
    "verifica",
    "valida",
    "carrega",
    "insere",
    "padrão",
    "já",
];

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn sources() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    walk(&root.join("src"), &mut all);
    walk(&root.join("templates"), &mut all);
    all.push(root.join("build.rs"));
    all.retain(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
        name != "pt-BR.toml" && matches!(ext, "rs" | "lua" | "tyl" | "html" | "toml" | "md" | "css")
    });
    all.sort();
    all
}

/// Test code may carry Portuguese fixtures that exercise UTF-8 handling.
fn test_code_starts_at(path: &Path, lines: &[&str]) -> usize {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if name == "tests.rs" || name.ends_with("_tests.rs") {
        return 0;
    }
    lines
        .iter()
        .position(|l| l.trim() == "#[cfg(test)]")
        .unwrap_or(lines.len())
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//") || t.starts_with("--") || t.starts_with('#') || t.starts_with("<!--")
}

/// Portuguese without accents, which only shows in code (a message, an error), not just comments.
const PORTUGUESE_IN_CODE: &[&str] = &[
    "esperava",
    "recebeu",
    "contivesse",
    "nenhum",
    "nenhuma",
    "falhou",
    "invalido",
    "invalida",
    "encontrado",
    "encontrada",
    "primeiro",
    "bem",
    "vindo",
    "criado",
    "criar",
    "salvar",
    "excluir",
    "editar",
    "enviar",
    "voltar",
    "titulo",
    "descricao",
    "requisicao",
    "conexao",
    "funcao",
    "diretorio",
    "tabela",
];

fn has_portuguese_in_code(line: &str) -> Option<&'static str> {
    let lower = line.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    PORTUGUESE_IN_CODE
        .iter()
        .copied()
        .find(|p| words.contains(p))
}

fn has_portuguese_word(line: &str) -> Option<&'static str> {
    let lower = line.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .collect();
    PORTUGUESE.iter().copied().find(|p| words.contains(p))
}

#[test]
fn the_source_is_written_in_english() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut problems = Vec::new();
    for path in sources() {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let test_from = test_code_starts_at(&path, &lines);
        for (i, line) in lines.iter().enumerate() {
            if i >= test_from || line.contains("pt-BR") {
                continue;
            }
            let rel = path.strip_prefix(root).unwrap_or(&path).display();
            if line.chars().any(|c| ACCENTS.contains(c)) {
                problems.push(format!("{rel}:{}: accented text: {}", i + 1, line.trim()));
            } else if !is_comment(line)
                && let Some(word) = has_portuguese_in_code(line)
            {
                problems.push(format!(
                    "{rel}:{}: Portuguese word '{word}' in code: {}",
                    i + 1,
                    line.trim()
                ));
            } else if is_comment(line)
                && let Some(word) = has_portuguese_word(line)
            {
                problems.push(format!(
                    "{rel}:{}: Portuguese word '{word}': {}",
                    i + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "Write messages and comments in English (an app's own language goes in locales/):\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_portuguese_catalogue_is_still_portuguese() {
    // The guard above skips this file on purpose; make sure that exemption is not hiding a swap.
    let text = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("templates/locales/pt-BR.toml"),
    )
    .unwrap();
    assert!(text.contains("é obrigatório"));
}
