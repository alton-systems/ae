//! O motor de argumentos compartilhado entre a paleta (docs/decisions/
//! 0013-linha-de-comando.md) e a linha de comando direta (`/`,
//! docs/decisions/0014-linha-de-comando-direta.md) — nome do comando
//! mais o texto do argumento digitado depois dele, com validação,
//! assinatura pra exibir e completar por tipo (`ae_commands::ArgKind`).
//! Sem UI nenhuma: quem desenha (`ui::draw_palette`/
//! `ui::echo_area_lines`) e quem decide quando entrar/sair do modo
//! de argumentos (`app.rs`) ficam de fora deste módulo.

use ae_commands::{ArgKind, ArgSpec};
use ae_keys::CatalogEntry;
use ae_translations::tr;

/// Os comandos que o modo de argumentos cobre nesta etapa — os
/// quatro que já tinham um prompt de teclado antes de existir uma
/// linha de comando, plus `replace` (docs/decisions/
/// 0017-search-and-replace.md §8), whose own prompt is `Space r`; `list-buffers` e `history-delete` ficam de
/// fora de propósito, e os comandos do registro `ae-commands`
/// (`edit`, `open_file`, `search` da ferramenta...) nunca entram
/// aqui — ver issue #52. Chaveado pelo **nome real** do catálogo,
/// nunca um apelido (quem chama já resolve antes de consultar).
///
/// Each `ArgSpec.name` is an interface-catalog key (docs/decisions/
/// 0016-i18n.md §2), not display text — `signature()` looks it up
/// through `tr!` instead of printing it as-is. The exhaustive test
/// below walks this very table, so a new row without a matching
/// `en.ftl` entry fails a test instead of shipping untranslated.
const COMMAND_LINE_ARG_SPECS: &[(&str, &[ArgSpec])] = &[
    (
        "goto-line",
        &[ArgSpec {
            name: "arg-name-line",
            kind: ArgKind::Number,
            optional: false,
        }],
    ),
    (
        "checkpoint-new",
        &[ArgSpec {
            name: "arg-name-name",
            kind: ArgKind::FreeText,
            optional: false,
        }],
    ),
    (
        "checkpoint-restore",
        &[ArgSpec {
            name: "arg-name-checkpoint",
            kind: ArgKind::Checkpoint,
            optional: false,
        }],
    ),
    (
        "search",
        &[ArgSpec {
            name: "arg-name-pattern",
            kind: ArgKind::FreeText,
            optional: false,
        }],
    ),
    // `/pattern/replacement/flags` (docs/decisions/
    // 0017-search-and-replace.md §8) — parsed by `replace::parse_sed`;
    // empty opens the `Space r` prompt instead, hence optional.
    (
        "replace",
        &[ArgSpec {
            name: "arg-name-expression",
            kind: ArgKind::FreeText,
            optional: true,
        }],
    ),
    // docs/decisions/0026-placement-notifications-scratchpad.md §3:
    // how long; alone, it toggles.
    (
        "do-not-disturb",
        &[ArgSpec {
            name: "arg-name-time",
            kind: ArgKind::Duration,
            optional: true,
        }],
    ),
];

/// A assinatura de `name`, se ele pedir argumento nesta etapa —
/// `None` pra qualquer outro nome do catálogo (ação sem argumento,
/// despachada direto por tecla/`CommandTarget`).
pub fn command_line_spec(name: &str) -> Option<&'static [ArgSpec]> {
    COMMAND_LINE_ARG_SPECS
        .iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, specs)| *specs)
}

/// Whether typing `name` alone and `Enter` asks for its argument first.
/// An optional time doesn't: `>dnd` runs at once. `replace`'s argument
/// is optional too, and there it opens its prompt.
pub fn asks_for_arguments(name: &str) -> bool {
    command_line_spec(name).is_some_and(|specs| {
        specs
            .iter()
            .any(|spec| !spec.optional || spec.kind != ArgKind::Duration)
    })
}

/// Como exibir o tipo de um `ArgKind` na assinatura — texto curto,
/// não o nome Rust da variante. Translated through the catalog
/// (docs/decisions/0016-i18n.md §2) — the exhaustive match (no `_`
/// arm) is the guard: a new `ArgKind` variant fails to compile here
/// until it's given a key.
fn arg_kind_label(catalog: &ae_translations::Catalog, kind: ArgKind) -> String {
    match kind {
        ArgKind::Path => tr!(catalog, "arg-kind-path"),
        ArgKind::Checkpoint => tr!(catalog, "arg-kind-checkpoint"),
        ArgKind::Number => tr!(catalog, "arg-kind-number"),
        ArgKind::FreeText => tr!(catalog, "arg-kind-free-text"),
        ArgKind::Duration => tr!(catalog, "arg-kind-duration"),
        ArgKind::Enum(_) => tr!(catalog, "arg-kind-enum"),
    }
}

/// Nome de um comando identificado, mais o texto do argumento ainda
/// sendo digitado — o que tanto `Palette::PaletteMode::Arguments`
/// quanto `CommandLine::CommandLineMode::Arguments` guardam. Não sabe
/// desenhar nada, não sabe de `ae_history` (quem chama passa os
/// nomes de checkpoint já prontos pra `complete`) e não executa o
/// comando (isso é `App`, que tem os buffers/documento de verdade).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandArgs {
    command_name: String,
    arg_input: String,
    /// O prefixo original que `complete` está ciclando — `None` até
    /// o primeiro `Tab` (zerado de novo por qualquer edição:
    /// `push_char`/`backspace`/`set`). Guardado separado de
    /// `arg_input` pra um `Tab` repetido continuar ciclando pelo
    /// mesmo conjunto de candidatos mesmo depois que `arg_input` já
    /// virou um nome completo — sem isso, o segundo `Tab` filtraria
    /// pelo nome inteiro já escolhido (ex. "antes-2"), que não é
    /// prefixo de "antes", perdendo o caminho de volta.
    completion_prefix: Option<String>,
}

impl CommandArgs {
    pub fn new(command_name: String, arg_input: String) -> Self {
        CommandArgs {
            command_name,
            arg_input,
            completion_prefix: None,
        }
    }

    pub fn command_name(&self) -> &str {
        &self.command_name
    }

    pub fn arg_input(&self) -> &str {
        &self.arg_input
    }

    pub fn push_char(&mut self, c: char) {
        self.arg_input.push(c);
        self.completion_prefix = None;
    }

    pub fn push_str(&mut self, text: &str) {
        self.arg_input.push_str(text);
        self.completion_prefix = None;
    }

    /// `false` se já não havia nada pra apagar — quem chama decide
    /// o que fazer então (ex.: voltar pro modo de digitar o nome).
    pub fn backspace(&mut self) -> bool {
        if self.arg_input.is_empty() {
            return false;
        }
        self.arg_input.pop();
        self.completion_prefix = None;
        true
    }

    fn spec(&self) -> Option<&'static [ArgSpec]> {
        command_line_spec(&self.command_name)
    }

    /// "{nome}: {tipo legível}" de cada `ArgSpec` — pra echo area
    /// mostrar a assinatura (docs/decisions/0013-linha-de-comando.md,
    /// item 1).
    pub fn signature(&self, catalog: &ae_translations::Catalog) -> Option<String> {
        let specs = self.spec()?;
        Some(
            specs
                .iter()
                .map(|spec| {
                    format!(
                        "{}: {}",
                        catalog.get(spec.name),
                        arg_kind_label(catalog, spec.kind)
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        )
    }

    /// Só `ArgKind::Number` (and `Duration`) valida aqui — cuja falha não
    /// deveria fechar a UI (docs/decisions/0013-linha-de-comando.md,
    /// item 1: "um erro de argumento aparece ali mesmo, sem fechar").
    /// `FreeText`/`Checkpoint` sempre passam (a recusa de nome vazio
    /// em `checkpoint_new`, por exemplo, já existe no comando em si).
    /// The same key as `App::goto_line`'s own invalid-line-number
    /// message — one message, two call sites (docs/decisions/0016-
    /// i18n.md).
    pub fn validation_error(&self, catalog: &ae_translations::Catalog) -> Option<String> {
        let spec = self.spec()?.first()?;
        if spec.kind == ArgKind::Number && self.arg_input.trim().parse::<usize>().is_err() {
            Some(tr!(catalog, "goto-invalid-line-number"))
        } else if spec.kind == ArgKind::Duration
            && !self.arg_input.trim().is_empty()
            && ae_commands::parse_duration(&self.arg_input).is_none()
        {
            Some(tr!(catalog, "invalid-duration", "typed" => self.arg_input.trim()))
        } else {
            None
        }
    }

    /// `true` só pra `ArgKind::Checkpoint` — pra quem chama
    /// (`App::complete_active_argument`) saber se vale a pena buscar
    /// os nomes de checkpoint do disco antes de chamar `complete`.
    pub fn needs_checkpoint_candidates(&self) -> bool {
        matches!(
            self.spec()
                .and_then(|specs| specs.first())
                .map(|spec| spec.kind),
            Some(ArgKind::Checkpoint)
        )
    }

    /// Substitui nome e argumento de uma vez — usado por
    /// `App::recall_command_line_history` (`Up`/`Down`), que troca os
    /// dois ao recuperar uma linha antiga do histórico.
    pub fn set(&mut self, command_name: String, arg_input: String) {
        self.command_name = command_name;
        self.arg_input = arg_input;
        self.completion_prefix = None;
    }

    /// Completa `arg_input` pelo `ArgKind` — só `Checkpoint` tem
    /// fonte de completar nesta etapa: cicla pro próximo nome de
    /// `candidates` cujo prefixo bate com `completion_prefix` (o
    /// texto digitado antes do primeiro `Tab` desta rodada — ver o
    /// campo), dando a volta no fim. `Number`/`FreeText` não têm
    /// fonte, então não fazem nada — devolve `false`. `candidates` já
    /// vem de fora (`ae_history::list_checkpoints`, em `app.rs`) pra
    /// este módulo não depender de `ae-history`.
    pub fn complete(&mut self, candidates: &[String]) -> bool {
        if !self.needs_checkpoint_candidates() {
            return false;
        }
        if self.completion_prefix.is_none() {
            self.completion_prefix = Some(self.arg_input.clone());
        }
        let prefix = self.completion_prefix.clone().unwrap_or_default();
        let mut names: Vec<&String> = candidates
            .iter()
            .filter(|name| name.starts_with(&prefix))
            .collect();
        names.sort();
        names.dedup();
        let next = match names.iter().position(|name| **name == self.arg_input) {
            Some(idx) => names.get((idx + 1) % names.len()),
            None => names.first(),
        };
        let Some(next) = next else {
            return false;
        };
        self.arg_input = (*next).clone();
        true
    }

    /// `"{nome real} {argumento}"` — a linha que entra no histórico
    /// persistido (`App::remember_command_line`).
    pub fn history_line(&self) -> String {
        format!("{} {}", self.command_name, self.arg_input)
    }
}

/// Quantos candidatos `CommandLine::complete_name` guarda no máximo
/// pra exibir, quando o prefixo bate com mais de um nome — uma lista
/// curta, no estilo Helix, não a lista inteira do catálogo.
const MAX_NAME_COMPLETIONS: usize = 10;

/// The mode of the direct command line (`/`, docs/decisions/0014-
/// linha-de-comando-direta.md). The first character typed, with `Name`
/// still empty, chooses among the four: `(` (Ashilla), `!` (shell) and
/// `?` (AI) keep only the text after the sign. `Enter` on an Ashilla
/// line evaluates `(` plus that text in your session's engine
/// (`App::execute_command_line_ashilla`); shell and AI only show a
/// fixed notice once (`App::push_command_line_char`). Anywhere else,
/// the three signs are ordinary characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandLineMode {
    /// Ainda digitando o nome do comando — `completions` é o que o
    /// último `Tab` achou (vazio até o primeiro `Tab`, ou depois de
    /// qualquer edição, que invalida a lista anterior).
    Name {
        typed: String,
        completions: Vec<String>,
    },
    /// Nome identificado — mesmo motor de argumentos da paleta
    /// (docs/decisions/0013-linha-de-comando.md).
    Arguments(CommandArgs),
    Ashilla(String),
    Shell(String),
    Ai(String),
}

/// A linha de comando direta em si — só o estado, sem UI
/// (`ui::echo_area_lines` desenha) e sem saber de `Document`/
/// `Machine` (quem decide quando entrar em `Arguments`, ou despachar
/// um nome, é `app.rs` — mesma separação de `Palette`).
pub struct CommandLine {
    mode: CommandLineMode,
}

impl CommandLine {
    pub fn new() -> Self {
        CommandLine {
            mode: CommandLineMode::Name {
                typed: String::new(),
                completions: Vec::new(),
            },
        }
    }

    pub fn mode(&self) -> &CommandLineMode {
        &self.mode
    }

    pub fn arguments(&self) -> Option<&CommandArgs> {
        match &self.mode {
            CommandLineMode::Arguments(args) => Some(args),
            _ => None,
        }
    }

    pub fn arguments_mut(&mut self) -> Option<&mut CommandArgs> {
        match &mut self.mode {
            CommandLineMode::Arguments(args) => Some(args),
            _ => None,
        }
    }

    pub fn enter_arguments(&mut self, command_name: String, arg_input: String) {
        self.mode = CommandLineMode::Arguments(CommandArgs::new(command_name, arg_input));
    }

    /// O texto digitado até agora, só em `CommandLineMode::Name`.
    pub fn typed(&self) -> Option<&str> {
        match &self.mode {
            CommandLineMode::Name { typed, .. } => Some(typed),
            _ => None,
        }
    }

    /// Digita um caractere comum. Primeiro caractere com `Name`
    /// ainda vazio: `(`/`!`/`?` decidem o modo (Ashilla/shell/IA) em
    /// vez de entrar no texto — em qualquer outra posição (`Name`
    /// não vazio, ou já dentro de `Arguments`/Ashilla/shell/IA), os
    /// três símbolos são caracteres comuns.
    pub fn push_char(&mut self, c: char) {
        let is_first_char =
            matches!(&self.mode, CommandLineMode::Name { typed, .. } if typed.is_empty());
        if is_first_char {
            match c {
                '(' => {
                    self.mode = CommandLineMode::Ashilla(String::new());
                    return;
                }
                '!' => {
                    self.mode = CommandLineMode::Shell(String::new());
                    return;
                }
                '?' => {
                    self.mode = CommandLineMode::Ai(String::new());
                    return;
                }
                _ => {}
            }
        }
        match &mut self.mode {
            CommandLineMode::Name { typed, completions } => {
                typed.push(c);
                completions.clear();
            }
            CommandLineMode::Arguments(args) => args.push_char(c),
            CommandLineMode::Ashilla(text)
            | CommandLineMode::Shell(text)
            | CommandLineMode::Ai(text) => {
                text.push(c);
            }
        }
    }

    /// Apaga um caractere. No início de `Arguments` sem nada mais pra
    /// apagar, volta pro modo `Name` com o nome do comando como texto
    /// — mesma UX de `Palette::exit_arguments` (PR #53), mesmo padrão
    /// aqui aplicado a um tipo diferente.
    pub fn backspace(&mut self) {
        match &mut self.mode {
            CommandLineMode::Name { typed, completions } => {
                typed.pop();
                completions.clear();
                return;
            }
            CommandLineMode::Arguments(args) => {
                if args.backspace() {
                    return;
                }
            }
            CommandLineMode::Ashilla(text)
            | CommandLineMode::Shell(text)
            | CommandLineMode::Ai(text) => {
                text.pop();
                return;
            }
        }
        // só chega aqui vindo de `Arguments` sem nada no argumento
        // pra apagar.
        let CommandLineMode::Arguments(args) = &self.mode else {
            return;
        };
        let command_name = args.command_name().to_string();
        self.mode = CommandLineMode::Name {
            typed: command_name,
            completions: Vec::new(),
        };
    }

    /// Completa `typed` (modo `Name`) por prefixo — sem diferenciar
    /// maiúsculas — contra o nome **e** os apelidos de cada
    /// `CatalogEntry` do catálogo atual. Um candidato só: completa
    /// pro nome real direto. Mais de um: completa pro prefixo comum
    /// entre eles e guarda até `MAX_NAME_COMPLETIONS` nomes pra
    /// exibir. Nenhum: não faz nada. Sem efeito fora do modo `Name`,
    /// ou com `typed` ainda vazio (nada digitado pra completar).
    pub fn complete_name(&mut self, catalog: &[CatalogEntry]) {
        let CommandLineMode::Name { typed, .. } = &self.mode else {
            return;
        };
        if typed.is_empty() {
            return;
        }
        let needle = typed.to_lowercase();
        let mut matches: Vec<&str> = Vec::new();
        for entry in catalog {
            let name_matches = entry.name.to_lowercase().starts_with(&needle);
            let alias_matches = entry
                .aliases
                .iter()
                .any(|alias| alias.to_lowercase().starts_with(&needle));
            if name_matches || alias_matches {
                matches.push(entry.name.as_str());
            }
        }
        matches.sort_unstable();
        matches.dedup();

        match matches.len() {
            0 => {}
            1 => {
                self.mode = CommandLineMode::Name {
                    typed: matches[0].to_string(),
                    completions: Vec::new(),
                };
            }
            _ => {
                let typed = longest_common_prefix(&matches);
                let completions = matches
                    .iter()
                    .take(MAX_NAME_COMPLETIONS)
                    .map(|name| name.to_string())
                    .collect();
                self.mode = CommandLineMode::Name { typed, completions };
            }
        }
    }
}

impl Default for CommandLine {
    fn default() -> Self {
        CommandLine::new()
    }
}

/// O maior prefixo comum entre todos os `names` — usado por
/// `CommandLine::complete_name` quando o `Tab` acha mais de um
/// candidato (mesma ideia do `Tab` de um shell). `names` nunca vazio
/// aqui (quem chama já tratou o caso de zero candidatos).
fn longest_common_prefix(names: &[&str]) -> String {
    let Some((&first, rest)) = names.split_first() else {
        return String::new();
    };
    let mut prefix_len = first.chars().count();
    for name in rest {
        let common = first
            .chars()
            .zip(name.chars())
            .take_while(|(a, b)| a == b)
            .count();
        prefix_len = prefix_len.min(common);
    }
    first.chars().take(prefix_len).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    #[test]
    fn signature_e_validation_error_seguem_o_argkind() {
        let catalog = english_catalog();

        let goto = CommandArgs::new("goto-line".to_string(), "abc".to_string());
        assert_eq!(goto.signature(&catalog), Some("line: number".to_string()));
        assert_eq!(
            goto.validation_error(&catalog),
            Some("Invalid line number.".to_string())
        );

        let goto_ok = CommandArgs::new("goto-line".to_string(), "3".to_string());
        assert_eq!(goto_ok.validation_error(&catalog), None);

        let name = CommandArgs::new("checkpoint-new".to_string(), String::new());
        assert_eq!(name.signature(&catalog), Some("name: text".to_string()));
        assert_eq!(name.validation_error(&catalog), None);
    }

    /// Exhaustive coverage (docs/decisions/0016-i18n.md §5): every
    /// `ArgSpec.name` in `COMMAND_LINE_ARG_SPECS` resolves to a real
    /// `en.ftl` key — the single source of truth is the table itself,
    /// so a new row without a catalog entry fails here.
    #[test]
    fn every_command_line_arg_spec_name_resolves_to_a_key_in_english() {
        let catalog = english_catalog();
        for (_, specs) in COMMAND_LINE_ARG_SPECS {
            for spec in *specs {
                assert_ne!(
                    catalog.get(spec.name),
                    spec.name,
                    "missing english catalog entry for {:?}",
                    spec.name
                );
            }
        }
    }

    #[test]
    fn complete_cicla_pelos_checkpoints_que_batem_o_prefixo() {
        let candidates = vec![
            "antes".to_string(),
            "antes-2".to_string(),
            "depois".to_string(),
        ];
        let mut args = CommandArgs::new("checkpoint-restore".to_string(), "antes".to_string());
        assert!(args.complete(&candidates));
        assert_eq!(args.arg_input(), "antes-2");
        assert!(args.complete(&candidates));
        assert_eq!(args.arg_input(), "antes"); // deu a volta

        let mut sem_prefixo = CommandArgs::new("checkpoint-restore".to_string(), "zzz".to_string());
        assert!(!sem_prefixo.complete(&candidates));
    }

    #[test]
    fn complete_nao_faz_nada_fora_de_checkpoint() {
        let mut args = CommandArgs::new("goto-line".to_string(), "1".to_string());
        assert!(!args.complete(&["1".to_string()]));
        assert_eq!(args.arg_input(), "1");
    }

    #[test]
    fn backspace_devolve_false_quando_ja_esta_vazio() {
        let mut args = CommandArgs::new("goto-line".to_string(), String::new());
        assert!(!args.backspace());
        args.push_char('1');
        assert!(args.backspace());
        assert_eq!(args.arg_input(), "");
    }

    /// docs/decisions/0014-linha-de-comando-direta.md — `(`/`!`/`?`
    /// como primeiro caractere (`Name` ainda vazio) decidem o submodo;
    /// generaliza a mesma ideia que o PR #53 já fez só pro `(` da
    /// paleta (docs/decisions/0013-linha-de-comando.md §6).
    #[test]
    fn sinais_no_primeiro_caractere_decidem_o_submodo() {
        let mut ashilla = CommandLine::new();
        ashilla.push_char('(');
        assert_eq!(ashilla.mode(), &CommandLineMode::Ashilla(String::new()));

        let mut shell = CommandLine::new();
        shell.push_char('!');
        assert_eq!(shell.mode(), &CommandLineMode::Shell(String::new()));

        let mut ai = CommandLine::new();
        ai.push_char('?');
        assert_eq!(ai.mode(), &CommandLineMode::Ai(String::new()));
    }

    /// Fora do primeiro caractere — nome já começado, ou já dentro de
    /// um dos quatro submodos — os três sinais são caracteres comuns.
    #[test]
    fn sinais_fora_do_primeiro_caractere_sao_caracteres_comuns() {
        let mut command_line = CommandLine::new();
        command_line.push_char('g');
        command_line.push_char('(');
        assert_eq!(
            command_line.typed(),
            Some("g("),
            "'(' no meio do nome é um caractere comum"
        );

        let mut ashilla = CommandLine::new();
        ashilla.push_char('(');
        ashilla.push_char('!');
        ashilla.push_char('?');
        assert_eq!(
            ashilla.mode(),
            &CommandLineMode::Ashilla("!?".to_string()),
            "dentro do Ashilla, '!' e '?' não trocam de submodo"
        );
    }

    fn catalog_entry(name: &str, aliases: &[&str]) -> CatalogEntry {
        CatalogEntry {
            name: name.to_string(),
            description: name.to_string(),
            keys: vec![ae_keys::Key::char('x')],
            ctrl: false,
            destructive: false,
            target: None,
            group: None,
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        }
    }

    #[test]
    fn complete_name_sem_candidato_nao_faz_nada() {
        let catalog = vec![catalog_entry("save", &[]), catalog_entry("quit", &[])];
        let mut command_line = CommandLine::new();
        for c in "zzz".chars() {
            command_line.push_char(c);
        }
        command_line.complete_name(&catalog);
        assert_eq!(command_line.typed(), Some("zzz"));
    }

    #[test]
    fn complete_name_com_um_candidato_completa_pro_nome_real() {
        let catalog = vec![catalog_entry("goto-line", &[]), catalog_entry("save", &[])];
        let mut command_line = CommandLine::new();
        for c in "got".chars() {
            command_line.push_char(c);
        }
        command_line.complete_name(&catalog);
        assert_eq!(command_line.typed(), Some("goto-line"));

        let CommandLineMode::Name { completions, .. } = command_line.mode() else {
            panic!("deveria continuar em Name");
        };
        assert!(completions.is_empty());
    }

    #[test]
    fn complete_name_com_varios_candidatos_completa_o_prefixo_comum_e_lista_os_nomes() {
        let catalog = vec![
            catalog_entry("checkpoint-new", &[]),
            catalog_entry("checkpoint-restore", &[]),
            catalog_entry("save", &[]),
        ];
        let mut command_line = CommandLine::new();
        for c in "check".chars() {
            command_line.push_char(c);
        }
        command_line.complete_name(&catalog);
        assert_eq!(command_line.typed(), Some("checkpoint-"));

        let CommandLineMode::Name { completions, .. } = command_line.mode() else {
            panic!("deveria continuar em Name");
        };
        assert_eq!(
            completions,
            &vec![
                "checkpoint-new".to_string(),
                "checkpoint-restore".to_string()
            ]
        );
    }

    #[test]
    fn complete_name_bate_tambem_por_apelido() {
        let catalog = vec![catalog_entry("save", &["w"]), catalog_entry("quit", &[])];
        let mut command_line = CommandLine::new();
        command_line.push_char('w');
        command_line.complete_name(&catalog);
        assert_eq!(command_line.typed(), Some("save"));
    }
}
