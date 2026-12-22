//! Os comandos nativos (docs/decisions/0006-ia-trabalha-pelo-nas.md
//! §1/§3/§8), cada um uma função Rust tipada registrada em
//! `register_all` — sem macro, sem núcleo em segundo plano ainda
//! (etapa 3a): chamam `Document`/`ae-history`/`ae-syntax` direto,
//! através do `Workspace`.

use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::context::CommandContext;
use crate::effect::Effect;
use crate::error::CommandError;
use crate::registry::{Registry, typed_command};

/// Todos os comandos nativos: marcados `exposed_to_ai: true` nesta
/// etapa — a marcação já existe (ADR 0006 §5/ADR 0007 §5: "estar no
/// registro não basta"), mas nenhum comando nativo tem razão pra
/// ficar de fora ainda. Um comando de usuário (quando o Ashilla
/// chegar) é que nasce privado por padrão.
pub fn register_all(registry: &mut Registry) {
    registry.register(typed_command(
        "open_file",
        "Opens a project file for reading and editing.",
        Effect::ReadFile,
        true,
        open_file,
    ));
    registry.register(typed_command(
        "read",
        "Reads a file with line numbers, optionally only a range of lines.",
        Effect::Pure,
        true,
        read,
    ));
    registry.register(typed_command(
        "search",
        "Finds a literal text in a file and returns the line of each occurrence.",
        Effect::Pure,
        true,
        search,
    ));
    registry.register(typed_command(
        "list_files",
        "Lists the project's files, honouring .gitignore.",
        Effect::ReadFile,
        true,
        list_files,
    ));
    registry.register(
        typed_command(
            "edit",
            "Replaces an exact text in a file; refuses if it is missing or occurs more than once. Saves to disk by default (save: false: buffer only).",
            Effect::WriteFile,
            true,
            edit,
        )
        .with_dynamic_effect(Effect::WriteFile, effect_for_save),
    );
    registry.register(
        typed_command(
            "replace",
            "Replaces every match of pattern in a file as one change. Literal unless regex: true; case is smart by default. Refuses if nothing matches or expected_count differs. Saves to disk by default (save: false: buffer only).",
            Effect::WriteFile,
            true,
            replace,
        )
        .with_dynamic_effect(Effect::WriteFile, effect_for_save),
    );
    registry.register(typed_command(
        "list_symbols",
        "Lists a file's symbols (Rust functions, structs, etc.; Markdown headings) with kind and lines.",
        Effect::ReadFile,
        true,
        list_symbols,
    ));
    registry.register(typed_command(
        "read_symbol",
        "Returns a symbol's full text by name; if the name is ambiguous, refuses and lists the candidates.",
        Effect::ReadFile,
        true,
        read_symbol,
    ));
    registry.register(typed_command(
        "show_diff",
        "Shows the text diff between two project checkpoints.",
        Effect::ReadFile,
        true,
        show_diff,
    ));
    registry.register(typed_command(
        "create_file",
        "Creates a new project file; refuses if it exists.",
        Effect::WriteFile,
        true,
        create_file,
    ));
    registry.register(typed_command(
        "checkpoint_create",
        "Creates a named checkpoint of the tracked files as they are now.",
        Effect::WriteHistory,
        true,
        checkpoint_create,
    ));
    registry.register(typed_command(
        "checkpoint_restore",
        "Restores the whole project to a checkpoint.",
        Effect::WriteFile,
        true,
        checkpoint_restore,
    ));
    registry.register(typed_command(
        "save_file",
        "Saves a file's changes to disk; refuses if the file changed on disk.",
        Effect::WriteFile,
        true,
        save_file,
    ));
}

/// Numera as linhas `from_line..=to_line` (1-indexadas, inclusive, já
/// dentro dos limites de `text`) de `text` com o número **absoluto**
/// de cada linha — nunca renumerado a partir de 1 quando
/// `from_line > 1` — formato que as leituras (`read`, cada ocorrência
/// de `search`, o trecho de `edit`, `read_symbol`) devolvem, pra que
/// a IA possa montar o `line_range` de um `edit` subsequente sem
/// contar linhas por conta própria (ADR 0006 §3/§8). `total_lines` só
/// entra na largura do preenchimento — pra que o número de uma linha
/// no meio do arquivo continue alinhado com o resto, mesmo quando só
/// um pedaço é devolvido.
fn numbered_lines(text: &str, from_line: usize, to_line: usize, total_lines: usize) -> String {
    let width = total_lines.max(1).to_string().len();
    text.lines()
        .enumerate()
        .skip(from_line.saturating_sub(1))
        .take(to_line.saturating_sub(from_line) + 1)
        .map(|(idx, line)| format!("{:>width$} {line}", idx + 1, width = width))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A linha (1-indexada) que contém o caractere `offset` de `text`.
fn line_number_for_offset(text: &str, offset: usize) -> usize {
    let mut line = 1;
    for (count, ch) in text.chars().enumerate() {
        if count >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
        }
    }
    line
}

/// O offset (em caracteres) de onde cada linha de `text` começa —
/// `offsets[0] == 0`; `offsets[n]` é o início da linha `n + 1`
/// (1-indexada). Usado por `edit` pra converter um `line_range` em
/// caracteres.
fn line_start_offsets(text: &str) -> Vec<usize> {
    let mut offsets = vec![0];
    let mut idx = 0;
    for ch in text.chars() {
        idx += 1;
        if ch == '\n' {
            offsets.push(idx);
        }
    }
    offsets
}

/// O intervalo de caracteres que cobre as linhas `from_line..=to_line`
/// (1-indexadas, inclusive) de `text`.
fn char_range_for_lines(text: &str, from_line: usize, to_line: usize) -> std::ops::Range<usize> {
    let offsets = line_start_offsets(text);
    let total = text.chars().count();
    let from_line = from_line.max(1);
    let to_line = to_line.max(from_line);
    let start = offsets.get(from_line - 1).copied().unwrap_or(total);
    let end = offsets.get(to_line).copied().unwrap_or(total);
    start..end.max(start)
}

/// Até três linhas de `text`, dentro de `bounds` (o mesmo intervalo de
/// caracteres que `edit` pesquisou por `old_text`), mais parecidas com
/// a primeira linha de `needle` — compõe a mensagem de
/// `CommandError::NoMatch` pra ajudar numa segunda tentativa, nunca
/// pra decidir uma correspondência de verdade (ADR 0006 §3: "nunca
/// adivinha"). Similaridade = Jaccard sobre o conjunto de palavras de
/// cada linha (`split_whitespace`); uma linha sem nenhuma palavra em
/// comum com `needle` nunca aparece — zero pistas é melhor que uma
/// pista sem relação nenhuma. Em caso de empate, a linha mais cedo no
/// arquivo vence, pra um resultado estável entre chamadas.
fn closest_lines(text: &str, bounds: &std::ops::Range<usize>, needle: &str) -> Vec<String> {
    let anchor = needle.lines().next().unwrap_or(needle);
    let anchor_words: std::collections::HashSet<&str> = anchor.split_whitespace().collect();
    if anchor_words.is_empty() {
        return Vec::new();
    }

    let total_chars = text.chars().count();
    let start_line = line_number_for_offset(text, bounds.start.min(total_chars));
    let end_line = line_number_for_offset(text, bounds.end.min(total_chars));

    let mut scored: Vec<(usize, usize, &str)> = text
        .lines()
        .enumerate()
        .map(|(idx, line)| (idx + 1, line))
        .filter(|(line_no, _)| *line_no >= start_line && *line_no <= end_line)
        .filter_map(|(line_no, line)| {
            let words: std::collections::HashSet<&str> = line.split_whitespace().collect();
            let intersection = anchor_words.intersection(&words).count();
            if intersection == 0 {
                return None;
            }
            // Jaccard escalado por 1000 pra comparar como inteiro, sem
            // depender de `f64: Ord` (não existe, por causa de `NaN`).
            let union = anchor_words.union(&words).count().max(1);
            Some((intersection * 1000 / union, line_no, line))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(3)
        .map(|(_, line_no, line)| format!("{line_no} {line}"))
        .collect()
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OpenFileArgs {
    // Absoluto ou relativo à raiz do projeto — todo campo `path`
    // deste registro aceita os dois (`Workspace::resolve`); descrito
    // só aqui pra não repetir a mesma frase em cada ferramenta e
    // inflar `tools/list` (ADR 0006 §8, revisão).
    #[schemars(description = "absolute or relative to the project root")]
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct OpenFileResult {
    pub path: String,
    /// Presente se o documento já estava aberto, o disco tinha
    /// mudado desde a última leitura, e havia alterações não salvas
    /// — foram descartadas ao recarregar (`Workspace::open_or_resync`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn open_file(ctx: &mut CommandContext, args: OpenFileArgs) -> Result<OpenFileResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    let warning = ctx.workspace.open_or_resync(&path)?;
    Ok(OpenFileResult {
        path: path.to_string_lossy().into_owned(),
        warning,
    })
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ReadArgs {
    pub path: String,
    // Fora dos limites do arquivo é tolerado, nunca um erro — só
    // resulta num intervalo vazio (ADR 0006 §8, etapa 3f-prep).
    #[serde(default)]
    #[schemars(description = "1-based; omit both lines to read the whole file")]
    pub start_line: Option<usize>,
    #[serde(default)]
    #[schemars(description = "1-based, inclusive")]
    pub end_line: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct ReadResult {
    /// O texto pedido, numerado (1-indexado, absoluto — não
    /// renumerado quando é só um intervalo). Quando `start_line`/
    /// `end_line` foi dado, a primeira linha é um cabeçalho
    /// ("linhas X–Y de N") dizendo qual intervalo saiu e quantas
    /// linhas o arquivo tem no total — omitido quando nenhum dos
    /// dois argumentos foi passado (o arquivo inteiro, como antes
    /// desta etapa).
    pub text: String,
    /// Presente se o arquivo mudou no disco desde a última leitura
    /// e este buffer tem alterações ainda não salvas — o texto acima
    /// ainda é o do buffer, não o do disco (`Workspace::sync_with_disk`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn read(ctx: &mut CommandContext, args: ReadArgs) -> Result<ReadResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    ctx.workspace.open(&path)?;
    let warning = ctx.workspace.sync_with_disk(&path)?;
    let document = ctx.workspace.document(&path)?;
    let full = document.full_text();
    let total = full.lines().count();

    let text = if args.start_line.is_none() && args.end_line.is_none() {
        numbered_lines(&full, 1, total.max(1), total)
    } else {
        let start = args.start_line.unwrap_or(1).max(1);
        let end = args.end_line.unwrap_or(total).min(total);
        if start > end || start > total {
            format!("lines 0–0 of {total}\n")
        } else {
            format!(
                "lines {start}–{end} of {total}\n{}",
                numbered_lines(&full, start, end, total)
            )
        }
    };

    Ok(ReadResult { text, warning })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    pub path: String,
    // Sem regex, por simplicidade.
    #[schemars(description = "literal text, no regex")]
    pub query: String,
}

#[derive(Debug, Serialize)]
pub struct SearchMatch {
    /// Número da linha (1-indexado).
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    /// Mesmo aviso de `ReadResult::warning`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn search(ctx: &mut CommandContext, args: SearchArgs) -> Result<SearchResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    let warning = ctx.workspace.sync_with_disk(&path)?;
    let document = ctx.workspace.document(&path)?;
    let text = document.full_text();
    let mut matches = Vec::new();
    if !args.query.is_empty() {
        for (idx, line) in text.lines().enumerate() {
            if line.contains(&args.query) {
                matches.push(SearchMatch {
                    line: idx + 1,
                    text: line.to_string(),
                });
            }
        }
    }
    Ok(SearchResult { matches, warning })
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ListFilesArgs {
    #[serde(default)]
    #[schemars(description = "default: the project root")]
    pub dir: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ListFilesResult {
    /// Caminhos relativos à raiz do projeto, em ordem alfabética.
    pub files: Vec<String>,
}

fn list_files(
    ctx: &mut CommandContext,
    args: ListFilesArgs,
) -> Result<ListFilesResult, CommandError> {
    let root = ctx.workspace.root().to_path_buf();
    let start = match &args.dir {
        Some(dir) => ctx.workspace.resolve(dir)?,
        None => root.clone(),
    };
    let mut files = Vec::new();
    // `require_git(false)`: o ae não exige um repositório Git (ADR
    // 0005 §6 — a raiz do projeto é a do Git *se houver um*, senão o
    // diretório onde foi iniciado) — `.gitignore` deve valer também
    // sem `.git`, não só dentro de um repositório de verdade.
    for entry in ignore::WalkBuilder::new(&start).require_git(false).build() {
        let entry =
            entry.map_err(|err| CommandError::Io(std::io::Error::other(err.to_string())))?;
        if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            let relative = entry.path().strip_prefix(&root).unwrap_or(entry.path());
            files.push(relative.to_string_lossy().into_owned());
        }
    }
    files.sort();
    Ok(ListFilesResult { files })
}

/// The effect of a call to a command with a `save` argument that
/// defaults to `true` (`edit`, `replace`): `WriteFile` when it saves,
/// `WriteBuffer` with `save: false`. Read straight from the raw JSON,
/// without going through the argument struct's `Deserialize`, because
/// approval is decided *before* the rest of the arguments are validated
/// (ADR 0006 §5). It must agree with `default_save`: if only one of
/// them changed, a call without `save` could run with a different
/// effect from the one that was approved.
fn effect_for_save(args: &serde_json::Value) -> Effect {
    if args
        .get("save")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
    {
        Effect::WriteFile
    } else {
        Effect::WriteBuffer
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EditArgs {
    pub path: String,
    // Precisa aparecer exatamente uma vez (dentro de `line_range`,
    // se dado) — `CommandError::NoMatch`/`Ambiguous` senão.
    #[schemars(description = "must occur exactly once")]
    pub old_text: String,
    pub new_text: String,
    #[serde(default)]
    #[schemars(description = "[first, last] lines, 1-based, where old_text is unique")]
    pub line_range: Option<[usize; 2]>,
    // Padrão `true` (revisão pós-benchmark, ADR 0006 §3/§5): sem o
    // núcleo em segundo plano (§2, etapa 3b), o buffer do processo
    // MCP é invisível pro usuário — uma edição não salva não tem uso
    // nenhum enquanto essa etapa não existir. Muda o efeito desta
    // chamada de `WriteBuffer` pra `WriteFile` por padrão
    // (`CommandSpec::effective_effect`), com a mesma aprovação e a
    // mesma regra de conflito de `save_file` (`DiskChanged` se o
    // disco mudou). `save: false` continua existindo pra quem quer só
    // editar o buffer sem gravar.
    #[serde(default = "default_save")]
    #[schemars(description = "default true; needs write permission")]
    pub save: bool,
}

fn default_save() -> bool {
    true
}

#[derive(Debug, Serialize)]
pub struct EditResult {
    pub from: usize,
    pub to: usize,
    /// `true` só quando `save` foi pedido e a gravação teve sucesso
    /// — uma recusa por conflito de disco já é um `CommandError`,
    /// nunca chega a construir este resultado.
    pub saved: bool,
    /// O trecho alterado, com até três linhas de contexto antes e
    /// depois, numerado com os mesmos números absolutos de `read` —
    /// pra a IA conferir o efeito sem precisar de um `read` extra
    /// (ADR 0006 §8, etapa 3f-prep).
    pub snippet: String,
    /// Mesmo aviso de `ReadResult::warning` — se presente, a busca
    /// por `old_text` abaixo ainda rodou contra o buffer (não contra
    /// o disco mudado), pra nunca descartar a edição pendente.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn edit(ctx: &mut CommandContext, args: EditArgs) -> Result<EditResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    ctx.workspace.open(&path)?;
    let warning = ctx.workspace.sync_with_disk(&path)?;
    let document = ctx.workspace.document(&path)?;
    let text = document.full_text();

    let bounds = match args.line_range {
        Some([from_line, to_line]) => char_range_for_lines(&text, from_line, to_line),
        None => 0..text.chars().count(),
    };

    let haystack: Vec<char> = text.chars().collect();
    let needle: Vec<char> = args.old_text.chars().collect();
    if needle.is_empty() {
        return Err(CommandError::NoMatch(Vec::new()));
    }

    let mut occurrences = Vec::new();
    let search_end = bounds.end.min(haystack.len());
    let mut i = bounds.start;
    while i + needle.len() <= search_end {
        if haystack[i..i + needle.len()] == needle[..] {
            occurrences.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }

    let from = match occurrences.len() {
        0 => {
            return Err(CommandError::NoMatch(closest_lines(
                &text,
                &bounds,
                &args.old_text,
            )));
        }
        1 => occurrences[0],
        count => return Err(CommandError::Ambiguous(count)),
    };
    let to = from + needle.len();

    let document = ctx.workspace.document_mut(&path).expect("checado acima");
    // No window/cursor involved — the AI tool surface (ADR 0006), not
    // an editing window — so a throwaway `Cursor` just satisfies the
    // signature (docs/decisions/0015-windows.md §1).
    let change =
        document.replace_region(&mut ae_text::Cursor::at_start(), from, to, &args.new_text);
    if let Some(tracking_warning) =
        ctx.workspace
            .record_change(ctx.author.clone(), "edit", &path, &change)?
    {
        ctx.warnings.push(tracking_warning);
    }

    let saved = if args.save {
        save_to_disk(ctx, &path)?;
        true
    } else {
        false
    };

    let updated_text = ctx.workspace.document(&path)?.full_text();
    let total_lines = updated_text.lines().count().max(1);
    let edit_start_line = line_number_for_offset(&updated_text, from);
    let edit_end_line = line_number_for_offset(&updated_text, from + args.new_text.chars().count());
    let context_start = edit_start_line.saturating_sub(3).max(1);
    let context_end = (edit_end_line + 3).min(total_lines);
    let snippet = numbered_lines(&updated_text, context_start, context_end, total_lines);

    Ok(EditResult {
        from,
        to,
        saved,
        snippet,
        warning,
    })
}

// How `replace` matches letter case — `ae_text::CaseMode` in the
// tool's JSON vocabulary. Plain comments, not doc comments, here and
// on `ReplaceArgs`: `schemars` would copy doc comments into the schema
// every AI session pays for in `tools/list` (ae-mcp's size budget).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ReplaceCase {
    // Case-insensitive unless the pattern has an uppercase letter.
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

impl From<ReplaceCase> for ae_text::CaseMode {
    fn from(case: ReplaceCase) -> Self {
        match case {
            ReplaceCase::Smart => ae_text::CaseMode::Smart,
            ReplaceCase::Sensitive => ae_text::CaseMode::Sensitive,
            ReplaceCase::Insensitive => ae_text::CaseMode::Insensitive,
        }
    }
}

// The `replace` tool's arguments: the same query the `Space r` prompt
// and `>replace` build (`ae_text::ReplaceQuery`), plus the tool-only
// `line_range`/`expected_count`/`save` —
// docs/decisions/0017-search-and-replace.md §8. Descriptions are kept
// to what the field name doesn't already say.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReplaceArgs {
    pub path: String,
    pub pattern: String,
    #[schemars(description = "with regex: $1/${name} groups, $$, \\n")]
    pub replacement: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case: ReplaceCase,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    #[schemars(description = "[first, last] lines, 1-based")]
    pub line_range: Option<[usize; 2]>,
    #[serde(default)]
    #[schemars(description = "refuse unless exactly this many matches")]
    pub expected_count: Option<usize>,
    // Default `true`, same as `edit` (`effect_for_save`).
    #[serde(default = "default_save")]
    pub save: bool,
}

#[derive(Debug, Serialize)]
pub struct ReplaceResult {
    /// How many matches were found and replaced.
    pub count: usize,
    /// The 1-based lines (in the text after the replace) where a
    /// replacement starts, without repeats.
    pub lines: Vec<usize>,
    pub saved: bool,
    /// Same warning as `ReadResult::warning`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn replace(ctx: &mut CommandContext, args: ReplaceArgs) -> Result<ReplaceResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    ctx.workspace.open(&path)?;
    let warning = ctx.workspace.sync_with_disk(&path)?;

    let query = ae_text::ReplaceQuery {
        pattern: args.pattern,
        replacement: args.replacement,
        regex: args.regex,
        case: args.case.into(),
        whole_word: args.whole_word,
    };
    let compiled = query.compile().map_err(CommandError::InvalidPattern)?;

    let document = ctx.workspace.document(&path)?;
    let scope = args.line_range.map(|[from_line, to_line]| {
        let range = char_range_for_lines(&document.full_text(), from_line, to_line);
        (range.start, range.end)
    });
    let found = document.find_replacements(&compiled, scope, usize::MAX);
    let count = found.items.len();
    if count == 0 {
        return Err(CommandError::PatternNotFound);
    }
    if let Some(expected) = args.expected_count
        && expected != count
    {
        return Err(CommandError::CountMismatch {
            expected,
            found: count,
        });
    }

    let document = ctx.workspace.document_mut(&path).expect("checked above");
    // No window/cursor involved — same as `edit`.
    let changes = document.apply_replacements(&mut ae_text::Cursor::at_start(), &found.items);
    if let Some(tracking_warning) =
        ctx.workspace
            .record_changes(ctx.author.clone(), "replace", &path, &changes)?
    {
        ctx.warnings.push(tracking_warning);
    }

    let saved = if args.save {
        save_to_disk(ctx, &path)?;
        true
    } else {
        false
    };

    // Changes are in sequential coordinates and document order, so each
    // one's `from` is already its final offset: only the ones after it
    // move, and they're to its right.
    let updated_text = ctx.workspace.document(&path)?.full_text();
    let mut lines: Vec<usize> = changes
        .iter()
        .map(|change| line_number_for_offset(&updated_text, change.from))
        .collect();
    lines.dedup();

    Ok(ReplaceResult {
        count,
        lines,
        saved,
        warning,
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ListSymbolsArgs {
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct SymbolSummary {
    /// `"fn"`, `"method"`, `"struct"`, `"enum"`, `"trait"`, `"impl"`,
    /// `"const"` ou `"mod"` em Rust; `"heading"` em Markdown.
    pub kind: String,
    /// Já qualificado (`Tipo::metodo`) quando for um método.
    pub name: String,
    pub start_line: usize,
    pub end_line: usize,
}

impl From<ae_syntax::Symbol> for SymbolSummary {
    fn from(symbol: ae_syntax::Symbol) -> Self {
        SymbolSummary {
            kind: symbol.kind.label().to_string(),
            name: symbol.name,
            start_line: symbol.start_line,
            end_line: symbol.end_line,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ListSymbolsResult {
    pub symbols: Vec<SymbolSummary>,
}

fn list_symbols(
    ctx: &mut CommandContext,
    args: ListSymbolsArgs,
) -> Result<ListSymbolsResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    ctx.workspace.open(&path)?;
    let source = ctx.workspace.document(&path)?.full_text();
    let symbols = ae_syntax::list_symbols(&path, &source)?;
    Ok(ListSymbolsResult {
        symbols: symbols.into_iter().map(SymbolSummary::from).collect(),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadSymbolArgs {
    pub path: String,
    // Aceita qualificado (`Tipo::metodo`) pra desambiguar entre
    // tipos diferentes com um método do mesmo nome.
    #[schemars(description = "Type::method to disambiguate")]
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct ReadSymbolResult {
    pub kind: String,
    pub name: String,
    /// O texto do símbolo inteiro — doc comments e atributos
    /// imediatamente acima inclusos, quando houver — numerado como
    /// `read`.
    pub text: String,
}

fn read_symbol(
    ctx: &mut CommandContext,
    args: ReadSymbolArgs,
) -> Result<ReadSymbolResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    ctx.workspace.open(&path)?;
    let source = ctx.workspace.document(&path)?.full_text();
    let symbols = ae_syntax::list_symbols(&path, &source)?;

    let matches: Vec<_> = symbols
        .into_iter()
        .filter(|s| s.name == args.name)
        .collect();
    let symbol = match matches.len() {
        0 => return Err(CommandError::SymbolNotFound(args.name)),
        1 => matches.into_iter().next().expect("checado acima"),
        _ => {
            return Err(CommandError::AmbiguousSymbol(
                matches
                    .iter()
                    .map(|s| format!("{} (line {})", s.name, s.start_line))
                    .collect(),
            ));
        }
    };

    let total = source.lines().count().max(1);
    let text = numbered_lines(&source, symbol.doc_start_line, symbol.end_line, total);
    Ok(ReadSymbolResult {
        kind: symbol.kind.label().to_string(),
        name: symbol.name,
        text,
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShowDiffArgs {
    #[schemars(description = "checkpoint id")]
    pub from_checkpoint: String,
    #[schemars(description = "checkpoint id")]
    pub to_checkpoint: String,
}

#[derive(Debug, Serialize)]
pub struct FileDiffSummary {
    pub path: String,
    pub change: String,
    pub unified: String,
}

#[derive(Debug, Serialize)]
pub struct ShowDiffResult {
    pub diffs: Vec<FileDiffSummary>,
}

fn show_diff(ctx: &mut CommandContext, args: ShowDiffArgs) -> Result<ShowDiffResult, CommandError> {
    let history_dir = ctx
        .workspace
        .history_dir()
        .ok_or(CommandError::HistoryUnavailable)?;
    let diffs = ae_history::diff(history_dir, &args.from_checkpoint, &args.to_checkpoint)?;
    Ok(ShowDiffResult {
        diffs: diffs
            .into_iter()
            .map(|d| FileDiffSummary {
                path: d.path,
                change: format!("{:?}", d.change),
                unified: d.unified,
            })
            .collect(),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CreateFileArgs {
    pub path: String,
    #[serde(default)]
    #[schemars(description = "default: empty")]
    pub content: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct CreateFileResult {
    pub path: String,
}

fn create_file(
    ctx: &mut CommandContext,
    args: CreateFileArgs,
) -> Result<CreateFileResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    if let Some(tracking_warning) = ctx.workspace.create(&path)? {
        ctx.warnings.push(tracking_warning);
    }
    if let Some(content) = &args.content
        && !content.is_empty()
    {
        let document = ctx
            .workspace
            .document_mut(&path)
            .expect("acabou de ser criado");
        let change = document.replace_all(&mut ae_text::Cursor::at_start(), content);
        document.save()?;
        ctx.workspace.record_last_save(&path, content, &ctx.author);
        if let Some(tracking_warning) =
            ctx.workspace
                .record_change(ctx.author.clone(), "create-file", &path, &change)?
        {
            ctx.warnings.push(tracking_warning);
        }
    }
    Ok(CreateFileResult {
        path: path.to_string_lossy().into_owned(),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SaveFileArgs {
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct SaveFileResult {
    pub path: String,
}

/// Grava no disco o que `edit` já mudou em memória — nunca aplica
/// nenhuma mudança de texto por conta própria. Recusa com
/// `DiskChanged` se o arquivo mudou no disco desde a última leitura
/// (`Workspace::sync_with_disk` devolvendo um aviso, não `None`) —
/// **continua recusando em qualquer tentativa seguinte**, enquanto a
/// mudança externa não for resolvida (`external_change_pending`,
/// dentro de `sync_with_disk`): salvar por cima perderia o que mudou
/// por fora — nunca sobrescreve trabalho de outro processo (revisão
/// da etapa 3c). Quem chama precisa reabrir com `open_file`
/// (`Workspace::open_or_resync`, que de fato recarrega e resolve a
/// pendência) antes de tentar salvar de novo. Abre `path` sozinho se
/// ainda não for um buffer (ADR 0006 §8, etapa 3f-prep) — nesse caso
/// não há nada em memória além do que já está no disco, então salvar
/// é um no-op sobre o próprio conteúdo lido.
fn save_file(ctx: &mut CommandContext, args: SaveFileArgs) -> Result<SaveFileResult, CommandError> {
    let path = ctx.workspace.resolve(&args.path)?;
    ctx.workspace.open(&path)?;
    save_to_disk(ctx, &path)?;
    Ok(SaveFileResult {
        path: path.to_string_lossy().into_owned(),
    })
}

/// O corpo de `save_file`, compartilhado com `edit(save: true)` (ADR
/// 0006 §8, etapa 3f-prep) — a mesma regra de conflito de disco vale
/// pros dois. `path` já deve ser o resultado de `resolve`, e já deve
/// estar aberto.
fn save_to_disk(ctx: &mut CommandContext, path: &Path) -> Result<(), CommandError> {
    if ctx.workspace.sync_with_disk(path)?.is_some() {
        return Err(CommandError::DiskChanged(path.display().to_string()));
    }
    ctx.workspace.save(path)?;
    let content = ctx.workspace.document(path)?.full_text();
    ctx.workspace.record_last_save(path, &content, &ctx.author);
    Ok(())
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CheckpointCreateArgs {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct CheckpointCreateResult {
    pub id: String,
    pub name: String,
    pub files: usize,
}

fn checkpoint_create(
    ctx: &mut CommandContext,
    args: CheckpointCreateArgs,
) -> Result<CheckpointCreateResult, CommandError> {
    let history_dir = ctx
        .workspace
        .history_dir()
        .ok_or(CommandError::HistoryUnavailable)?
        .to_path_buf();
    // Before the files are read: another process's edit made meanwhile
    // is then never older than a checkpoint that doesn't have it.
    let now = ae_history::now_unix();
    let tracked = ae_history::list_tracked(&history_dir)?;
    let files: Vec<(String, Vec<u8>)> = tracked
        .iter()
        .filter_map(|entry| {
            let content = ctx.workspace.current_content_for(&entry.path)?;
            Some((entry.path.clone(), content))
        })
        .collect();
    let created = ae_history::create_checkpoint(
        &history_dir,
        &args.name,
        ctx.author.clone(),
        now,
        false,
        &files,
    )?;
    Ok(CheckpointCreateResult {
        id: created.manifest.id,
        name: created.manifest.name,
        files: created.manifest.files.len(),
    })
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CheckpointRestoreArgs {
    #[schemars(description = "checkpoint id")]
    pub id: String,
}

/// Como `checkpoint_restore` escreve de verdade — a mesma trait que
/// `ae::App` implementa pra `@ r` (docs/decisions/0006,
/// "restaurar sem duplicação": a orquestração em si
/// (`ae_history::restore`) é uma função só, compartilhada; só isto
/// muda entre os dois lados). `current_content`/`write` reaproveitam
/// os métodos que `edit`/`create_file` já usam.
impl ae_history::RestoreTarget for CommandContext<'_> {
    fn current_content(&self, path: &str) -> Option<Vec<u8>> {
        self.workspace.current_content_for(path)
    }

    fn write(&mut self, path: &str, content: &str) -> std::io::Result<()> {
        let change = self
            .workspace
            .write_file(path, content)
            .map_err(command_error_to_io)?;
        self.workspace
            .record_last_save(Path::new(path), content, &self.author);
        let tracking_warning = self
            .workspace
            .record_change(
                self.author.clone(),
                "restore-checkpoint",
                Path::new(path),
                &change,
            )
            .map_err(command_error_to_io)?;
        if let Some(tracking_warning) = tracking_warning {
            self.warnings.push(tracking_warning);
        }
        Ok(())
    }
}

fn command_error_to_io(err: CommandError) -> std::io::Error {
    match err {
        CommandError::Io(err) => err,
        other => std::io::Error::other(other.to_string()),
    }
}

fn checkpoint_restore(
    ctx: &mut CommandContext,
    args: CheckpointRestoreArgs,
) -> Result<ae_history::RestoreReport, CommandError> {
    let history_dir = ctx
        .workspace
        .history_dir()
        .ok_or(CommandError::HistoryUnavailable)?
        .to_path_buf();

    let checkpoints = ae_history::list_checkpoints(&history_dir)?;
    let checkpoint = checkpoints
        .into_iter()
        .find(|c| c.id == args.id)
        .ok_or_else(|| {
            CommandError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("checkpoint {:?} not found", args.id),
            ))
        })?;

    let canonical_root = ctx.workspace.canonical_root()?;
    let author = ctx.author.clone();
    let report = ae_history::restore(
        &history_dir,
        &canonical_root,
        &checkpoint,
        author,
        ae_history::now_unix(),
        // Stored only: the editor's checkpoint list builds its own
        // label for an automatic checkpoint.
        &format!("before restoring {}", checkpoint.name),
        ctx,
    )?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use ae_history::{Author, Journal};

    use super::*;
    use crate::context::Workspace;

    /// Um projeto novo, de brinquedo, com histórico ligado — journal
    /// e `history_dir` de verdade (checkpoints precisam dele), numa
    /// pasta temporária que é limpa ao sair de escopo.
    fn workspace(project: &std::path::Path) -> Workspace {
        let history_dir = project.join(".history");
        std::fs::create_dir_all(&history_dir).expect("criar pasta de histórico");
        let journal = Journal::open(&history_dir).expect("abrir journal");
        Workspace::new(project)
            .with_history_dir(history_dir)
            .with_journal(journal)
    }

    fn ctx<'a>(workspace: &'a mut Workspace, author: Author) -> CommandContext<'a> {
        CommandContext {
            workspace,
            author,
            approved_effects: std::collections::HashSet::new(),
            warnings: Vec::new(),
        }
    }

    fn write(dir: &std::path::Path, name: &str, content: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, content).expect("escrever arquivo de teste");
        path
    }

    /// A named pipe stands for a slow read: its reader waits for its
    /// writer, which edits the file and lets the second change first.
    #[cfg(unix)]
    #[test]
    fn an_edit_made_while_a_checkpoint_reads_keeps_its_author() {
        let dir = tempfile::tempdir().unwrap();
        let mut ws = workspace(dir.path());
        let history_dir = dir.path().join(".history");
        let path = dir.path().join("pipe.txt");
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        let key = path.display().to_string();
        ae_history::ensure_tracked(&history_dir, &key, Some(b"text")).unwrap();

        let (journal_dir, file) = (history_dir.clone(), key.clone());
        std::thread::spawn(move || {
            let mut pipe = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            let edited = ae_history::now_unix();
            let mut journal = Journal::open(&journal_dir).unwrap();
            journal
                .record(edited, Author::External, "edit", file, 0, 0, "", "new ")
                .unwrap();
            journal.flush(edited).unwrap();
            while ae_history::now_unix() <= edited {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            std::io::Write::write_all(&mut pipe, b"text").unwrap();
        });

        let args = CheckpointCreateArgs {
            name: "before".to_string(),
        };
        checkpoint_create(&mut ctx(&mut ws, Author::User), args).unwrap();
        let since = ae_history::list_checkpoints(&history_dir).unwrap()[0].created_at;
        let authors = ae_history::attribute_hunk(&history_dir, &key, since, (0, 4)).unwrap();
        assert_eq!(authors, [Author::External]);
    }

    #[test]
    fn open_file_e_read_devolvem_texto_numerado() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "primeira\nsegunda\nterceira");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);

        open_file(
            &mut context,
            OpenFileArgs {
                path: path.to_string_lossy().into_owned(),
            },
        )
        .expect("abrir");
        let result = read(
            &mut context,
            ReadArgs {
                path: path.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .expect("ler");

        assert_eq!(result.text, "1 primeira\n2 segunda\n3 terceira");
    }

    /// ADR 0006 §8 (etapa 3f-prep): `read` abre o arquivo sozinho —
    /// não precisa mais de um `open_file` antes.
    #[test]
    fn read_abre_o_arquivo_sozinho_se_ainda_nao_estiver_aberto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "primeira\nsegunda");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);

        let result = read(
            &mut context,
            ReadArgs {
                path: path.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .expect("ler devia abrir o arquivo sozinho");
        assert_eq!(result.text, "1 primeira\n2 segunda");
    }

    #[test]
    fn search_devolve_a_linha_de_cada_ocorrencia() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "um gato\num cachorro\noutro gato");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path = path.to_string_lossy().into_owned();
        open_file(&mut context, OpenFileArgs { path: path.clone() }).expect("abrir");

        let result = search(
            &mut context,
            SearchArgs {
                path,
                query: "gato".to_string(),
            },
        )
        .expect("buscar");

        assert_eq!(result.matches.len(), 2);
        assert_eq!(result.matches[0].line, 1);
        assert_eq!(result.matches[1].line, 3);
    }

    #[test]
    fn list_files_lista_recursivo_respeitando_gitignore() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        write(dir.path(), ".gitignore", "ignorado.txt\n");
        write(dir.path(), "visivel.txt", "");
        write(dir.path(), "ignorado.txt", "");
        std::fs::create_dir_all(dir.path().join("sub")).expect("criar subpasta");
        write(dir.path().join("sub").as_path(), "dentro.txt", "");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);

        let result = list_files(&mut context, ListFilesArgs { dir: None }).expect("listar");

        assert!(result.files.contains(&"visivel.txt".to_string()));
        assert!(result.files.contains(&"sub/dentro.txt".to_string()));
        assert!(!result.files.contains(&"ignorado.txt".to_string()));
    }

    #[test]
    fn edit_substitui_texto_exato_e_journala_com_o_autor_certo() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola mundo");
        let mut ws = workspace(dir.path());
        let author = Author::Ai {
            agent: "teste".to_string(),
            session: "s1".to_string(),
        };
        let mut context = ctx(&mut ws, author.clone());
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");

        let result = edit(
            &mut context,
            EditArgs {
                path: path_str.clone(),
                old_text: "mundo".to_string(),
                new_text: "terra".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar");
        assert_eq!((result.from, result.to), (4, 9));

        let text = read(
            &mut context,
            ReadArgs {
                path: path_str.clone(),
                ..Default::default()
            },
        )
        .expect("ler")
        .text;
        assert_eq!(text, "1 ola terra");

        ws.journal_mut()
            .expect("journal")
            .flush(ae_history::now_unix())
            .expect("flush");
        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        let entries = ae_history::file_history(&history_dir, &path_str).expect("ler journal");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].author, author);
        assert_eq!(entries[0].command, "edit");
    }

    #[test]
    fn edit_recusa_quando_texto_antigo_nao_existe() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola mundo");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path = path.to_string_lossy().into_owned();
        open_file(&mut context, OpenFileArgs { path: path.clone() }).expect("abrir");

        let err = edit(
            &mut context,
            EditArgs {
                path,
                old_text: "universo".to_string(),
                new_text: "terra".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect_err("devia recusar");
        assert!(
            matches!(&err, CommandError::NoMatch(candidates) if candidates.is_empty()),
            "sem nenhuma palavra em comum com 'ola mundo', não devia sugerir nada: {err:?}"
        );
    }

    /// Correção pós-benchmark (ADR 0006 §3): `NoMatch` mostra até três
    /// linhas parecidas da região pesquisada, pra ajudar numa segunda
    /// tentativa — nunca aplica nada nelas, só sugere.
    #[test]
    fn edit_recusa_mostrando_linhas_parecidas_quando_old_text_nao_existe() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let file_path = write(
            dir.path(),
            "a.txt",
            "fn soma_dois(a: i32) -> i32 {\nfn soma_tres(a: i32) -> i32 {\nqualquer outra coisa aqui\n",
        );
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path = file_path.to_string_lossy().into_owned();
        open_file(&mut context, OpenFileArgs { path: path.clone() }).expect("abrir");

        let err = edit(
            &mut context,
            EditArgs {
                path,
                old_text: "fn soma_dois(a: i32, b: i32) -> i32 {".to_string(),
                new_text: "".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect_err("devia recusar — old_text não bate com nenhuma linha exata");

        let CommandError::NoMatch(candidates) = &err else {
            panic!("esperava NoMatch, veio {err:?}");
        };
        assert!(
            !candidates.is_empty(),
            "devia sugerir ao menos uma linha parecida"
        );
        assert!(
            candidates.len() <= 3,
            "no máximo três sugestões: {candidates:?}"
        );
        assert_eq!(
            candidates[0], "1 fn soma_dois(a: i32) -> i32 {",
            "a linha mais parecida (mesmo nome de função) devia vir primeiro: {candidates:?}"
        );
        assert!(
            !candidates.iter().any(|c| c.contains("qualquer")),
            "linha sem nenhuma palavra em comum não devia aparecer: {candidates:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&file_path).unwrap(),
            "fn soma_dois(a: i32) -> i32 {\nfn soma_tres(a: i32) -> i32 {\nqualquer outra coisa aqui\n",
            "uma sugestão nunca aplica nada — o arquivo continua intacto"
        );
    }

    #[test]
    fn edit_recusa_quando_texto_antigo_e_ambiguo_e_aceita_com_line_range() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "gato\ncachorro\ngato");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path = path.to_string_lossy().into_owned();
        open_file(&mut context, OpenFileArgs { path: path.clone() }).expect("abrir");

        let err = edit(
            &mut context,
            EditArgs {
                path: path.clone(),
                old_text: "gato".to_string(),
                new_text: "cão".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect_err("devia recusar por ambiguidade");
        assert!(matches!(err, CommandError::Ambiguous(2)));

        let result = edit(
            &mut context,
            EditArgs {
                path: path.clone(),
                old_text: "gato".to_string(),
                new_text: "cão".to_string(),
                line_range: Some([3, 3]),
                save: false,
            },
        )
        .expect("editar desambiguado");
        assert!(result.from > 0);

        let text = read(
            &mut context,
            ReadArgs {
                path,
                ..Default::default()
            },
        )
        .expect("ler")
        .text;
        assert_eq!(text, "1 gato\n2 cachorro\n3 cão");
    }

    #[test]
    fn create_file_cria_e_recusa_se_ja_existir() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path = dir.path().join("novo.txt").to_string_lossy().into_owned();

        create_file(
            &mut context,
            CreateFileArgs {
                path: path.clone(),
                content: Some("oi".to_string()),
            },
        )
        .expect("criar");
        assert_eq!(std::fs::read_to_string(&path).expect("ler"), "oi");

        let err = create_file(
            &mut context,
            CreateFileArgs {
                path,
                content: None,
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::Io(_)));
    }

    #[test]
    fn checkpoint_create_e_show_diff() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "versao 1");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");
        edit(
            &mut context,
            EditArgs {
                path: path_str.clone(),
                old_text: "versao 1".to_string(),
                new_text: "versao 1 editada".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar pra rastrear o arquivo");

        let first = checkpoint_create(
            &mut context,
            CheckpointCreateArgs {
                name: "primeiro".to_string(),
            },
        )
        .expect("criar checkpoint");
        assert_eq!(first.files, 1);

        edit(
            &mut context,
            EditArgs {
                path: path_str,
                old_text: "editada".to_string(),
                new_text: "editada de novo".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar de novo");
        let second = checkpoint_create(
            &mut context,
            CheckpointCreateArgs {
                name: "segundo".to_string(),
            },
        )
        .expect("criar segundo checkpoint");

        let diff = show_diff(
            &mut context,
            ShowDiffArgs {
                from_checkpoint: first.id,
                to_checkpoint: second.id,
            },
        )
        .expect("mostrar diff");
        assert_eq!(diff.diffs.len(), 1);
        assert_eq!(diff.diffs[0].change, "Modified");
    }

    #[test]
    fn checkpoint_restore_volta_o_arquivo_e_cria_automatico_antes_de_restaurar() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "original");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");
        edit(
            &mut context,
            EditArgs {
                path: path_str.clone(),
                old_text: "original".to_string(),
                new_text: "original rastreado".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar pra rastrear");

        let checkpoint = checkpoint_create(
            &mut context,
            CheckpointCreateArgs {
                name: "antes-da-mudanca".to_string(),
            },
        )
        .expect("criar checkpoint");

        edit(
            &mut context,
            EditArgs {
                path: path_str.clone(),
                old_text: "rastreado".to_string(),
                new_text: "mudado".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar de novo");

        let result = checkpoint_restore(&mut context, CheckpointRestoreArgs { id: checkpoint.id })
            .expect("restaurar");
        assert_eq!(result.restored, vec![path_str.clone()]);
        assert!(result.failed.is_empty());

        let text = read(
            &mut context,
            ReadArgs {
                path: path_str,
                ..Default::default()
            },
        )
        .expect("ler")
        .text;
        assert_eq!(text, "1 original rastreado");

        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        let checkpoints = ae_history::list_checkpoints(&history_dir).expect("listar");
        assert!(
            checkpoints
                .iter()
                .any(|c| c.automatic && c.name.starts_with("before restoring"))
        );
    }

    #[test]
    fn buffer_limpo_recarrega_do_disco_antes_de_ler() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "original");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");

        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&path, "mudou por fora").expect("simular mudança externa");

        let result = read(
            &mut context,
            ReadArgs {
                path: path_str,
                ..Default::default()
            },
        )
        .expect("ler");
        assert_eq!(result.text, "1 mudou por fora");
        assert!(result.warning.is_none());
    }

    #[test]
    fn buffer_com_alteracoes_avisa_em_vez_de_recarregar() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "original");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");
        edit(
            &mut context,
            EditArgs {
                path: path_str.clone(),
                old_text: "original".to_string(),
                new_text: "original editado".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar");

        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&path, "mudou por fora").expect("simular mudança externa");

        let result = read(
            &mut context,
            ReadArgs {
                path: path_str,
                ..Default::default()
            },
        )
        .expect("ler");
        assert_eq!(
            result.text, "1 original editado",
            "o buffer com alterações não deveria ter sido descartado"
        );
        assert!(result.warning.is_some());
    }

    #[test]
    fn save_file_recusado_sem_aprovacao_e_aceito_com_ela() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let author = Author::Ai {
            agent: "teste".to_string(),
            session: "s1".to_string(),
        };
        let mut context = ctx(&mut ws, author);
        let mut registry = Registry::new();
        register_all(&mut registry);

        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");

        let err = registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect_err("devia recusar sem aprovação");
        assert!(matches!(err, CommandError::NeedsApproval { .. }));

        context.approved_effects.insert(Effect::WriteFile);
        registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("devia aceitar com a aprovação concedida");
    }

    /// ADR 0006 §5 (etapa 3d): a checagem de aprovação só existe pra
    /// quem não é `Author::User` — uma ação do usuário, editando
    /// direto, nunca pede aprovação de si mesma, mesmo pra um efeito
    /// que pediria de qualquer outro autor (`save_file`, `WriteFile`).
    #[test]
    fn acao_do_usuario_nunca_pede_aprovacao() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let mut registry = Registry::new();
        register_all(&mut registry);

        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");

        registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("usuário nunca precisa de aprovação, mesmo sem approved_effects");
    }

    /// ADR 0006 §5 (revisão da etapa 3d): a checagem vale pra **todo**
    /// autor que não seja `Author::User` — não só `Author::Ai`. Uma
    /// extensão (`Extension`) ou uma mudança detectada por fora
    /// (`External`) nascem bloqueadas por padrão igual a um agente,
    /// sem precisar de uma exceção própria no dia em que algo de
    /// verdade as produzir.
    #[test]
    fn extensao_e_externo_tambem_pedem_aprovacao_como_um_agente() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let mut registry = Registry::new();
        register_all(&mut registry);

        for author in [
            Author::Extension {
                name: "rustfmt".to_string(),
            },
            Author::External,
        ] {
            let mut context = ctx(&mut ws, author.clone());
            let path_str = path.to_string_lossy().into_owned();
            registry
                .run(
                    "open_file",
                    &mut context,
                    serde_json::json!({ "path": path_str }),
                )
                .expect("abrir");

            let err = registry
                .run(
                    "save_file",
                    &mut context,
                    serde_json::json!({ "path": path_str }),
                )
                .expect_err(&format!("{author:?} devia precisar de aprovação"));
            assert!(matches!(err, CommandError::NeedsApproval { .. }));
        }
    }

    #[test]
    fn save_file_recusa_quando_o_disco_mudou_desde_a_ultima_leitura() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        context.approved_effects.insert(Effect::WriteFile);
        let mut registry = Registry::new();
        register_all(&mut registry);

        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({
                    "path": path_str,
                    "old_text": "ola",
                    "new_text": "ola editado",
                    "save": false,
                }),
            )
            .expect("editar");

        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&path, "mudou por fora").expect("simular mudança externa");

        let err = registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect_err("devia recusar");
        assert!(matches!(err, CommandError::DiskChanged(_)));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "mudou por fora",
            "nunca deveria ter sobrescrito a mudança externa"
        );

        // Tentar de novo, sem nenhuma escrita nova no meio: continua
        // recusando — a primeira tentativa não pode ter "consumido" a
        // pendência só por ter conferido o disco (o bug que motivou
        // este teste: `check_external_change` já atualiza o
        // mtime/tamanho conhecidos na primeira chamada, então uma
        // segunda checagem sem mudança nova nenhuma via `None` ali
        // mesmo com a mudança anterior ainda sem resolver).
        let err = registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect_err("devia recusar de novo, sem nenhuma escrita nova no meio");
        assert!(matches!(err, CommandError::DiskChanged(_)));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "mudou por fora",
            "a segunda tentativa também não pode sobrescrever a mudança externa"
        );

        // `open_file` é a saída que a mensagem de erro indica: traz o
        // conteúdo do disco, descartando a edição não salva da IA.
        let opened = registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("reabrir devia funcionar");
        assert!(
            opened["warning"].as_str().is_some_and(|w| !w.is_empty()),
            "reabrir devia avisar que descartou a edição não salva: {opened}"
        );
        let read_result = registry
            .run(
                "read",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("ler devia funcionar");
        assert_eq!(read_result["text"], "1 mudou por fora");

        // Com o buffer resincronizado, editar e salvar funcionam —
        // e preservam o que o outro processo escreveu.
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({
                    "path": path_str,
                    "old_text": "mudou por fora",
                    "new_text": "mudou por fora, e a IA editou por cima",
                    "save": false,
                }),
            )
            .expect("editar devia funcionar depois de reabrir");
        registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("salvar devia funcionar depois de reabrir e editar");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "mudou por fora, e a IA editou por cima",
            "o conteúdo do outro processo devia continuar na base do arquivo final"
        );
    }

    #[test]
    fn read_com_intervalo_devolve_cabecalho_e_linhas_pedidas() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "um\ndois\ntres\nquatro\ncinco");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        let result = read(
            &mut context,
            ReadArgs {
                path: path_str,
                start_line: Some(2),
                end_line: Some(4),
            },
        )
        .expect("ler intervalo");

        assert_eq!(result.text, "lines 2–4 of 5\n2 dois\n3 tres\n4 quatro");
    }

    #[test]
    fn read_com_intervalo_fora_dos_limites_e_tolerante() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "um\ndois\ntres");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        // end_line além do fim do arquivo: clampa pro total, sem erro.
        let result = read(
            &mut context,
            ReadArgs {
                path: path_str.clone(),
                start_line: Some(2),
                end_line: Some(100),
            },
        )
        .expect("ler intervalo além do fim");
        assert_eq!(result.text, "lines 2–3 of 3\n2 dois\n3 tres");

        // start_line além do fim do arquivo: intervalo vazio, sem erro.
        let result = read(
            &mut context,
            ReadArgs {
                path: path_str,
                start_line: Some(50),
                end_line: None,
            },
        )
        .expect("ler com start_line fora dos limites");
        assert_eq!(result.text, "lines 0–0 of 3\n");
    }

    /// ADR 0006 §8 (etapa 3f-prep): `edit` abre o arquivo sozinho —
    /// não precisa mais de um `open_file` antes.
    #[test]
    fn edit_abre_o_arquivo_sozinho_se_ainda_nao_estiver_aberto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola mundo");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);

        let result = edit(
            &mut context,
            EditArgs {
                path: path.to_string_lossy().into_owned(),
                old_text: "mundo".to_string(),
                new_text: "terra".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar devia abrir o arquivo sozinho");
        assert_eq!((result.from, result.to), (4, 9));
        assert!(!result.saved);
    }

    /// ADR 0006 §8 (etapa 3f-prep): `save_file` abre o arquivo
    /// sozinho — como não há nada em memória além do que já está no
    /// disco, salvar é um no-op sobre o próprio conteúdo lido.
    #[test]
    fn save_file_abre_o_arquivo_sozinho_se_ainda_nao_estiver_aberto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);

        save_file(
            &mut context,
            SaveFileArgs {
                path: path.to_string_lossy().into_owned(),
            },
        )
        .expect("salvar devia abrir o arquivo sozinho");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ola");
    }

    /// ADR 0006 §8 (etapa 3f-prep): o resultado de `edit` inclui o
    /// trecho alterado com até três linhas de contexto antes e
    /// depois, numeradas com os números absolutos do arquivo.
    #[test]
    fn edit_devolve_trecho_com_contexto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let text = "linha1\nlinha2\nlinha3\nALVO\nlinha5\nlinha6\nlinha7\nlinha8";
        let path = write(dir.path(), "a.txt", text);
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");

        let result = edit(
            &mut context,
            EditArgs {
                path: path_str,
                old_text: "ALVO".to_string(),
                new_text: "MUDOU".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("editar");

        assert_eq!(
            result.snippet,
            "1 linha1\n2 linha2\n3 linha3\n4 MUDOU\n5 linha5\n6 linha6\n7 linha7"
        );
    }

    /// ADR 0006 §5/§8 (etapa 3f-prep, revisão pós-benchmark): `edit`
    /// por padrão (sem `save`, que agora vale `true`), pedido por um
    /// autor que não é o usuário, pede aprovação de `write-file` como
    /// `save_file` já pedia — e, sem aprovação, nem chega a gravar no
    /// disco (a edição em memória continuaria isolada caso a chamada
    /// tivesse sido aceita só parcialmente, o que nunca acontece aqui:
    /// o `Registry` recusa antes de chamar `edit` de verdade).
    /// `save: false` explícito é o único jeito de editar sem aprovação
    /// — e, nesse caso, nada vai pro disco mesmo com o efeito liberado
    /// depois.
    #[test]
    fn edit_por_padrao_pede_aprovacao_de_write_file_pra_quem_nao_e_usuario() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let author = Author::Ai {
            agent: "teste".to_string(),
            session: "s1".to_string(),
        };
        let mut context = ctx(&mut ws, author);
        let mut registry = Registry::new();
        register_all(&mut registry);
        let path_str = path.to_string_lossy().into_owned();

        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");

        // Sem save (o padrão): pede aprovação de write-file, nada vai
        // pro disco sem ela.
        let err = registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "ola", "new_text": "oi" }),
            )
            .expect_err("sem aprovação, o padrão (save implícito) devia recusar");
        assert!(matches!(
            err,
            CommandError::NeedsApproval {
                effect: Effect::WriteFile,
                ..
            }
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "ola",
            "nada devia ter ido pro disco"
        );

        // Com save: false explícito, edita livremente, sem aprovação
        // nenhuma — o efeito volta a ser WriteBuffer.
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "ola", "new_text": "oi", "save": false }),
            )
            .expect("save: false não devia precisar de aprovação");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "ola",
            "save: false nunca grava no disco, aprovado ou não"
        );

        // Com a aprovação concedida, o padrão (sem save) grava no
        // disco na mesma chamada.
        context.approved_effects.insert(Effect::WriteFile);
        let result = registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "oi", "new_text": "oi de novo" }),
            )
            .expect("devia aceitar com a aprovação concedida");
        assert_eq!(result["saved"], true);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "oi de novo",
            "devia ter gravado no disco nesta mesma chamada"
        );
    }

    /// ADR 0006 §8 (etapa 3f-prep): a mesma regra de conflito de
    /// disco de `save_file` vale pro `save` de `edit` — se o buffer
    /// já tinha uma edição não salva quando o disco mudou por fora
    /// (o mesmo cenário que `save_file` recusa), a edição em memória
    /// desta chamada ainda acontece, mas a chamada inteira recusa
    /// (nada vai pro disco).
    #[test]
    fn edit_com_save_recusa_se_o_disco_mudou() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();
        open_file(
            &mut context,
            OpenFileArgs {
                path: path_str.clone(),
            },
        )
        .expect("abrir");
        edit(
            &mut context,
            EditArgs {
                path: path_str.clone(),
                old_text: "ola".to_string(),
                new_text: "ola editado".to_string(),
                line_range: None,
                save: false,
            },
        )
        .expect("primeira edição, só em memória");

        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&path, "mudou por fora").expect("simular mudança externa");

        let err = edit(
            &mut context,
            EditArgs {
                path: path_str,
                old_text: "editado".to_string(),
                new_text: "editado e a IA editou de novo".to_string(),
                line_range: None,
                save: true,
            },
        )
        .expect_err("devia recusar o save por conflito de disco");
        assert!(matches!(err, CommandError::DiskChanged(_)));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "mudou por fora",
            "nunca deveria ter sobrescrito a mudança externa"
        );
    }

    /// ADR 0006 §8 (etapa 3f-prep): `list_symbols`/`read_symbol` num
    /// arquivo Rust real do próprio repositório (este mesmo crate,
    /// `effect.rs`, copiado pra dentro da raiz do `Workspace` de
    /// teste — `resolve` recusaria o caminho original, fora dela) —
    /// método qualificado e doc comments inclusos.
    #[test]
    fn list_symbols_e_read_symbol_em_arquivo_rust_real_do_repositorio() {
        let real_content = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/effect.rs"),
        )
        .expect("ler o arquivo real do repositório");
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "effect.rs", &real_content);
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        let listed = list_symbols(
            &mut context,
            ListSymbolsArgs {
                path: path_str.clone(),
            },
        )
        .expect("listar símbolos");
        let effect_enum = listed
            .symbols
            .iter()
            .find(|s| s.name == "Effect")
            .expect("deveria achar o enum Effect");
        assert_eq!(effect_enum.kind, "enum");
        assert!(
            listed
                .symbols
                .iter()
                .any(|s| s.name == "Effect::policy_key" && s.kind == "method"),
            "deveria achar o método qualificado Effect::policy_key: {listed:?}"
        );

        let read = read_symbol(
            &mut context,
            ReadSymbolArgs {
                path: path_str,
                name: "Effect::policy_key".to_string(),
            },
        )
        .expect("ler o símbolo qualificado");
        assert_eq!(read.kind, "method");
        assert!(
            read.text.contains("pedem aprovação"),
            "devia incluir o doc comment logo acima: {}",
            read.text
        );
    }

    #[test]
    fn read_symbol_recusa_nome_ambiguo_listando_candidatos() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(
            dir.path(),
            "a.rs",
            "pub struct Dup { x: i32 }\n\npub struct Dup { y: i32 }\n",
        );
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        let err = read_symbol(
            &mut context,
            ReadSymbolArgs {
                path: path_str,
                name: "Dup".to_string(),
            },
        )
        .expect_err("devia recusar por ambiguidade");
        match err {
            CommandError::AmbiguousSymbol(candidates) => {
                assert_eq!(candidates.len(), 2);
                assert!(candidates[0].contains("line 1"));
                assert!(candidates[1].contains("line 3"));
            }
            other => panic!("esperava AmbiguousSymbol, veio {other:?}"),
        }
    }

    #[test]
    fn read_symbol_recusa_nome_inexistente() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.rs", "pub fn existe() {}\n");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        let err = read_symbol(
            &mut context,
            ReadSymbolArgs {
                path: path_str,
                name: "nao_existe".to_string(),
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::SymbolNotFound(_)));
    }

    #[test]
    fn list_symbols_em_markdown_usa_titulos_como_simbolos() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(
            dir.path(),
            "a.md",
            "# Título\ntexto\n## Subtítulo\nmais texto\n",
        );
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        let result = list_symbols(&mut context, ListSymbolsArgs { path: path_str })
            .expect("listar símbolos do Markdown");

        assert_eq!(result.symbols.len(), 2);
        assert_eq!(result.symbols[0].kind, "heading");
        assert_eq!(result.symbols[0].name, "Título");
        assert_eq!(result.symbols[1].name, "Subtítulo");
    }

    #[test]
    fn list_symbols_recusa_linguagem_nao_suportada() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.py", "def f():\n    pass\n");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let path_str = path.to_string_lossy().into_owned();

        let err = list_symbols(&mut context, ListSymbolsArgs { path: path_str })
            .expect_err("devia recusar linguagem não suportada");
        assert!(matches!(err, CommandError::UnsupportedLanguage(_)));
    }

    /// ADR 0006 §6 (etapa 3e): a primeira mudança efetiva de uma
    /// sessão de IA cria um checkpoint automático "antes da sessão de
    /// <agent>" — uma segunda mudança efetiva, na mesma sessão, não
    /// cria um segundo.
    #[test]
    fn primeira_mudanca_efetiva_de_uma_sessao_cria_checkpoint_automatico_uma_vez_so() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        let mut context = ctx(&mut ws, author.clone());
        let mut registry = Registry::new();
        register_all(&mut registry);
        let path_str = path.to_string_lossy().into_owned();

        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "ola", "new_text": "oi", "save": false }),
            )
            .expect("editar");
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "oi", "new_text": "oi de novo", "save": false }),
            )
            .expect("editar de novo, mesma sessão");

        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        let checkpoints = ae_history::list_checkpoints(&history_dir).expect("listar checkpoints");
        let session_checkpoints: Vec<_> = checkpoints
            .iter()
            .filter(|c| c.automatic && c.author == author)
            .collect();
        assert_eq!(
            session_checkpoints.len(),
            1,
            "deveria existir exatamente um checkpoint de sessão, mesmo com duas edições: {checkpoints:?}"
        );
        assert!(
            session_checkpoints[0]
                .name
                .starts_with("before the claude-code session"),
            "{}",
            session_checkpoints[0].name
        );
    }

    /// Bug "chaves legadas": uma chave relativa (de antes da chave
    /// canônica) e uma absoluta fora da raiz do projeto, já
    /// rastreadas em `originals/` antes desta sessão começar, não
    /// deveriam entrar no checkpoint automático de sessão — ele copia
    /// todo `originals::list`, e sem o filtro essas duas chaves
    /// apareceriam em toda revisão desta sessão, mesmo não tendo nada
    /// a ver com ela.
    #[test]
    fn checkpoint_de_sessao_ignora_chaves_legadas_invalidas() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        // Chaves já rastreadas antes desta sessão, de um jeito que
        // `ae_history::is_valid_project_key` nunca produziria hoje.
        ae_history::ensure_tracked(&history_dir, "legado.rs", None).expect("rastrear legado");
        ae_history::ensure_tracked(&history_dir, "/fora/da/raiz/sample.txt", Some(b"outro"))
            .expect("rastrear fora da raiz");

        let author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        let mut context = ctx(&mut ws, author.clone());
        let mut registry = Registry::new();
        register_all(&mut registry);
        let path_str = path.to_string_lossy().into_owned();

        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "ola", "new_text": "oi", "save": false }),
            )
            .expect("editar");

        let checkpoints = ae_history::list_checkpoints(&history_dir).expect("listar checkpoints");
        let session_checkpoint = checkpoints
            .iter()
            .find(|c| c.automatic && c.author == author)
            .expect("deveria existir o checkpoint de sessão");
        let paths: Vec<&str> = session_checkpoint
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert!(
            !paths.contains(&"legado.rs") && !paths.contains(&"/fora/da/raiz/sample.txt"),
            "chaves inválidas não deveriam entrar no checkpoint de sessão: {paths:?}"
        );
    }

    /// ADR 0006 §6 (etapa 3e): o autor é `Author::User`, nunca ganha
    /// o checkpoint automático de sessão — só sessão de IA tem um.
    #[test]
    fn usuario_editando_direto_nao_cria_checkpoint_de_sessao() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let mut registry = Registry::new();
        register_all(&mut registry);
        let path_str = path.to_string_lossy().into_owned();

        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "ola", "new_text": "oi" }),
            )
            .expect("editar");

        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        let checkpoints = ae_history::list_checkpoints(&history_dir).expect("listar checkpoints");
        assert!(
            checkpoints.is_empty(),
            "usuário editando direto não deveria criar checkpoint algum: {checkpoints:?}"
        );
    }

    /// ADR 0006 §6: restaurar o checkpoint de sessão desfaz tudo que
    /// a sessão mudou — reverte o que já existia (`a.txt`) e manda
    /// pra lixeira o que a sessão criou (`b.txt`).
    #[test]
    fn restaurar_checkpoint_de_sessao_desfaz_tudo_que_ela_mudou() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path_a = write(dir.path(), "a.txt", "a original");
        let mut ws = workspace(dir.path());
        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        let author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        let mut context = ctx(&mut ws, author.clone());
        context.approved_effects.insert(Effect::WriteFile);
        let mut registry = Registry::new();
        register_all(&mut registry);
        let path_a_str = path_a.to_string_lossy().into_owned();

        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_a_str }),
            )
            .expect("abrir");
        registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_a_str, "old_text": "a original", "new_text": "a editado" }),
            )
            .expect("editar");
        registry
            .run(
                "save_file",
                &mut context,
                serde_json::json!({ "path": path_a_str }),
            )
            .expect("salvar");

        let path_b = dir.path().join("b.txt");
        let path_b_str = path_b.to_string_lossy().into_owned();
        registry
            .run(
                "create_file",
                &mut context,
                serde_json::json!({ "path": path_b_str, "content": "arquivo novo da sessão" }),
            )
            .expect("criar");

        let checkpoints = ae_history::list_checkpoints(&history_dir).expect("listar checkpoints");
        let session_checkpoint = checkpoints
            .iter()
            .find(|c| c.automatic && c.author == author)
            .expect("deveria existir um checkpoint de sessão")
            .clone();

        // Isola a lixeira de verdade do usuário rodando o teste — a
        // restauração abaixo vai mover "b.txt" pra ela (criado só
        // depois do checkpoint de sessão).
        let trash_home = tempfile::tempdir().expect("diretório temporário");
        unsafe {
            std::env::set_var("XDG_DATA_HOME", trash_home.path());
        }

        let canonical_root = context
            .workspace
            .canonical_root()
            .expect("canonicalizar raiz");
        let report = ae_history::restore(
            &history_dir,
            &canonical_root,
            &session_checkpoint,
            Author::User,
            ae_history::now_unix(),
            "before restoring",
            &mut context,
        )
        .expect("restaurar");

        assert_eq!(report.restored, vec![path_a_str.clone()]);
        assert_eq!(report.trashed, vec![path_b_str]);
        assert_eq!(std::fs::read_to_string(&path_a).unwrap(), "a original");
        assert!(
            !path_b.exists(),
            "b.txt deveria ter sido movido pra lixeira"
        );
    }

    /// Issue #24: `ensure_tracked` falhando (aqui, forçado: um
    /// arquivo comum no lugar de `originals/`) não trava o comando
    /// nem é descartado em silêncio — o resultado continua de
    /// sucesso, com o aviso no campo `warning`.
    #[test]
    fn ensure_tracked_falhando_aparece_como_aviso_no_resultado() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola");
        let mut ws = workspace(dir.path());
        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        std::fs::write(history_dir.join("originals"), "não é uma pasta").expect("forçar a colisão");

        let mut context = ctx(&mut ws, Author::User);
        let mut registry = Registry::new();
        register_all(&mut registry);
        let path_str = path.to_string_lossy().into_owned();

        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");
        let result = registry
            .run(
                "edit",
                &mut context,
                serde_json::json!({ "path": path_str, "old_text": "ola", "new_text": "oi" }),
            )
            .expect("editar deveria funcionar mesmo com o aviso");

        assert!(
            result["warning"]
                .as_str()
                .is_some_and(|w| w.to_lowercase().contains("history")),
            "deveria avisar que não conseguiu guardar o original: {result}"
        );
    }

    #[test]
    fn registry_exposes_all_thirteen_commands_with_an_effect() {
        let mut registry = Registry::new();
        register_all(&mut registry);

        assert_eq!(registry.specs().len(), 13);
        let edit_spec = registry.get("edit").expect("edit deveria existir");
        assert_eq!(edit_spec.effect, Effect::WriteFile);
        assert!(registry.get("comando-que-nao-existe").is_none());
        assert!(
            registry.specs().iter().all(|spec| spec.exposed_to_ai),
            "every command should be marked as exposed to the AI"
        );
    }

    /// ADR 0006 §5/§8 (etapa 3f-prep, revisão pós-benchmark): o
    /// efeito de `edit` depende do argumento `save`, que agora é
    /// `true` por padrão — `max_effect` (usado só pra anotação MCP
    /// estática) é sempre o pior caso (`WriteFile`, que também é o
    /// efeito de repouso agora), mas `effective_effect` por chamada
    /// muda com o argumento, caindo pra `WriteBuffer` só quando
    /// `save: false` é passado explicitamente.
    #[test]
    fn edit_tem_efeito_dependente_do_argumento_save() {
        let mut registry = Registry::new();
        register_all(&mut registry);
        let edit_spec = registry.get("edit").expect("edit deveria existir");

        assert_eq!(edit_spec.max_effect, Effect::WriteFile);
        assert_eq!(
            edit_spec.effective_effect(&serde_json::json!({})),
            Effect::WriteFile,
            "sem save, o padrão agora é gravar no disco"
        );
        assert_eq!(
            edit_spec.effective_effect(&serde_json::json!({ "save": false })),
            Effect::WriteBuffer
        );
        assert_eq!(
            edit_spec.effective_effect(&serde_json::json!({ "save": true })),
            Effect::WriteFile
        );
    }

    #[test]
    fn registry_run_despacha_por_nome_via_json() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = write(dir.path(), "a.txt", "ola mundo");
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, Author::User);
        let mut registry = Registry::new();
        register_all(&mut registry);

        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "open_file",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("open_file via registry");
        let result = registry
            .run(
                "read",
                &mut context,
                serde_json::json!({ "path": path_str }),
            )
            .expect("read via registry");
        assert_eq!(result["text"], "1 ola mundo");

        let err = registry
            .run("inexistente", &mut context, serde_json::json!({}))
            .expect_err("devia recusar comando desconhecido");
        assert!(matches!(err, CommandError::UnknownCommand(_)));
    }

    /// A raiz de um `Workspace` de teste, numa subpasta de um
    /// `TempDir` — não o `TempDir` em si, pra ter um nível acima
    /// (fora da raiz, mas ainda dentro do `TempDir` que será limpo
    /// ao sair de escopo) onde `../` e um symlink possam apontar.
    fn project_root(dir: &std::path::Path) -> PathBuf {
        let root = dir.join("projeto");
        std::fs::create_dir_all(&root).expect("criar raiz do projeto de teste");
        root
    }

    #[test]
    fn open_file_recusa_caminho_que_sai_da_raiz_com_ponto_ponto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_root(dir.path());
        write(dir.path(), "fora.txt", "fora da raiz");
        let mut ws = workspace(&root);
        let mut context = ctx(&mut ws, Author::User);

        let err = open_file(
            &mut context,
            OpenFileArgs {
                path: "../fora.txt".to_string(),
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::OutsideRoot(_)));
    }

    #[test]
    fn read_recusa_caminho_absoluto_fora_da_raiz() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_root(dir.path());
        let outside = write(dir.path(), "fora.txt", "fora da raiz");
        let mut ws = workspace(&root);
        let mut context = ctx(&mut ws, Author::User);

        let err = read(
            &mut context,
            ReadArgs {
                path: outside.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::OutsideRoot(_)));
    }

    #[test]
    #[cfg(unix)]
    fn open_file_recusa_symlink_dentro_do_projeto_apontando_pra_fora() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_root(dir.path());
        let outside = write(dir.path(), "secreto.txt", "fora da raiz");
        std::os::unix::fs::symlink(&outside, root.join("link.txt")).expect("criar symlink");
        let mut ws = workspace(&root);
        let mut context = ctx(&mut ws, Author::User);

        let err = open_file(
            &mut context,
            OpenFileArgs {
                path: "link.txt".to_string(),
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::OutsideRoot(_)));
    }

    #[test]
    fn create_file_recusa_caminho_que_sai_da_raiz_com_ponto_ponto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_root(dir.path());
        let mut ws = workspace(&root);
        let mut context = ctx(&mut ws, Author::User);

        let err = create_file(
            &mut context,
            CreateFileArgs {
                path: "../fora.txt".to_string(),
                content: None,
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::OutsideRoot(_)));
        assert!(!dir.path().join("fora.txt").exists());
    }

    #[test]
    fn create_file_recusa_caminho_absoluto_fora_da_raiz() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_root(dir.path());
        let outside_dir = tempfile::tempdir().expect("outro diretório temporário");
        let outside_path = outside_dir.path().join("fora.txt");
        let mut ws = workspace(&root);
        let mut context = ctx(&mut ws, Author::User);

        let err = create_file(
            &mut context,
            CreateFileArgs {
                path: outside_path.to_string_lossy().into_owned(),
                content: Some("conteudo".to_string()),
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::OutsideRoot(_)));
        assert!(!outside_path.exists());
    }

    #[test]
    #[cfg(unix)]
    fn create_file_recusa_symlink_pendurado_dentro_do_projeto_apontando_pra_fora() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_root(dir.path());
        let outside_dir = tempfile::tempdir().expect("outro diretório temporário");
        // o destino do link nunca é criado — testa que um link
        // *pendurado* (sem `exists() == true`) também é recusado,
        // não só um que já aponta pra um arquivo existente.
        let outside_target = outside_dir.path().join("nunca-criado.txt");
        std::os::unix::fs::symlink(&outside_target, root.join("link.txt"))
            .expect("criar symlink pendurado");
        let mut ws = workspace(&root);
        let mut context = ctx(&mut ws, Author::User);

        let err = create_file(
            &mut context,
            CreateFileArgs {
                path: "link.txt".to_string(),
                content: Some("conteudo".to_string()),
            },
        )
        .expect_err("devia recusar");
        assert!(matches!(err, CommandError::Io(_)));
        assert!(!outside_target.exists());
    }

    // ---- replace (docs/decisions/0017-search-and-replace.md §8) ----

    fn ai_author() -> Author {
        Author::Ai {
            agent: "test".to_string(),
            session: "s1".to_string(),
        }
    }

    fn replace_args(path: &str, pattern: &str, replacement: &str) -> ReplaceArgs {
        ReplaceArgs {
            path: path.to_string(),
            pattern: pattern.to_string(),
            replacement: replacement.to_string(),
            regex: false,
            case: ReplaceCase::Smart,
            whole_word: false,
            line_range: None,
            expected_count: None,
            save: false,
        }
    }

    fn buffer_text(context: &mut CommandContext, path: &str) -> String {
        context
            .workspace
            .document(std::path::Path::new(path))
            .expect("open")
            .full_text()
    }

    #[test]
    fn replace_changes_every_match_as_one_journal_group_with_the_ai_as_author() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "a.txt", "foo\nbar foo\nfoo");
        let path_str = path.to_string_lossy().into_owned();
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, ai_author());

        let result =
            replace(&mut context, replace_args(&path_str, "foo", "quux")).expect("replace");
        assert_eq!(result.count, 3);
        assert_eq!(result.lines, vec![1, 2, 3]);
        assert!(!result.saved);
        assert_eq!(buffer_text(&mut context, &path_str), "quux\nbar quux\nquux");

        ws.journal_mut()
            .expect("journal")
            .flush(ae_history::now_unix())
            .expect("flush");
        let history_dir = ws.history_dir().expect("history_dir").to_path_buf();
        let entries = ae_history::file_history(&history_dir, &path_str).expect("journal");
        assert_eq!(entries.len(), 3);
        assert!(
            entries
                .iter()
                .all(|e| e.author == ai_author() && e.command == "replace")
        );
        let group = entries[0].group.clone().expect("grouped");
        assert!(
            entries
                .iter()
                .all(|e| e.group.as_deref() == Some(group.as_str()))
        );
    }

    #[test]
    fn replace_regex_with_capture_groups_and_whole_word() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "a.rs", "let x = 1;\nlet xs = 2;");
        let path_str = path.to_string_lossy().into_owned();
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, ai_author());

        let args = ReplaceArgs {
            regex: true,
            whole_word: true,
            ..replace_args(&path_str, r"let (x) =", "let mut $1 =")
        };
        let result = replace(&mut context, args).expect("replace");
        assert_eq!(result.count, 1);
        assert_eq!(
            buffer_text(&mut context, &path_str),
            "let mut x = 1;\nlet xs = 2;"
        );
    }

    #[test]
    fn replace_refuses_on_count_mismatch_without_changing_anything() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "a.txt", "a a a");
        let path_str = path.to_string_lossy().into_owned();
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, ai_author());

        let args = ReplaceArgs {
            expected_count: Some(2),
            ..replace_args(&path_str, "a", "b")
        };
        let err = replace(&mut context, args).expect_err("3 matches, 2 expected");
        assert!(matches!(
            err,
            CommandError::CountMismatch {
                expected: 2,
                found: 3
            }
        ));
        assert_eq!(buffer_text(&mut context, &path_str), "a a a");

        let args = ReplaceArgs {
            expected_count: Some(3),
            ..replace_args(&path_str, "a", "b")
        };
        replace(&mut context, args).expect("count matches");
        assert_eq!(buffer_text(&mut context, &path_str), "b b b");
    }

    #[test]
    fn replace_refuses_when_nothing_matches_or_the_pattern_is_invalid() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "a.txt", "abc");
        let path_str = path.to_string_lossy().into_owned();
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, ai_author());

        let err = replace(&mut context, replace_args(&path_str, "zzz", "y")).unwrap_err();
        assert!(matches!(err, CommandError::PatternNotFound));

        let args = ReplaceArgs {
            regex: true,
            ..replace_args(&path_str, "(a", "y")
        };
        let err = replace(&mut context, args).unwrap_err();
        assert!(matches!(
            err,
            CommandError::InvalidPattern(ae_text::ReplaceError::InvalidRegex(_))
        ));

        let args = ReplaceArgs {
            regex: true,
            ..replace_args(&path_str, "(a)", "$2")
        };
        let err = replace(&mut context, args).unwrap_err();
        assert!(matches!(
            err,
            CommandError::InvalidPattern(ae_text::ReplaceError::UnknownGroup(_))
        ));
        assert_eq!(buffer_text(&mut context, &path_str), "abc");
    }

    #[test]
    fn replace_line_range_limits_the_matches() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "a.txt", "x\nx\nx\nx");
        let path_str = path.to_string_lossy().into_owned();
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, ai_author());

        let args = ReplaceArgs {
            line_range: Some([2, 3]),
            ..replace_args(&path_str, "x", "y")
        };
        let result = replace(&mut context, args).expect("replace");
        assert_eq!(result.lines, vec![2, 3]);
        assert_eq!(buffer_text(&mut context, &path_str), "x\ny\ny\nx");
    }

    #[test]
    fn replace_effect_depends_on_save_like_edit() {
        let mut registry = Registry::new();
        register_all(&mut registry);
        let spec = registry.get("replace").expect("replace is registered");
        assert!(spec.exposed_to_ai);
        assert_eq!(spec.max_effect, Effect::WriteFile);
        assert_eq!(
            spec.effective_effect(&serde_json::json!({})),
            Effect::WriteFile
        );
        assert_eq!(
            spec.effective_effect(&serde_json::json!({ "save": false })),
            Effect::WriteBuffer
        );
    }

    #[test]
    fn replace_saves_by_default_only_once_write_file_is_approved() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = write(dir.path(), "a.txt", "old old");
        let path_str = path.to_string_lossy().into_owned();
        let mut ws = workspace(dir.path());
        let mut context = ctx(&mut ws, ai_author());
        let mut registry = Registry::new();
        register_all(&mut registry);
        let args = serde_json::json!({ "path": path_str, "pattern": "old", "replacement": "new" });

        let err = registry
            .run("replace", &mut context, args.clone())
            .expect_err("saving needs approval");
        assert!(matches!(
            err,
            CommandError::NeedsApproval {
                effect: Effect::WriteFile,
                ..
            }
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old old");

        context.approved_effects.insert(Effect::WriteFile);
        let result = registry
            .run("replace", &mut context, args)
            .expect("approved");
        assert_eq!(result["count"], 2);
        assert_eq!(result["saved"], true);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new new");
    }
}
