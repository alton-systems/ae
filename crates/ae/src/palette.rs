//! A paleta de comandos (`* Espaço`, docs/keys.md
//! "paleta de comandos") — uma sobreposição de busca sobre o catálogo
//! de comandos do keymap (`ae_keys::Machine::command_catalog`), sem
//! mexer no buffer (`App::palette`, `ui::draw_palette`). Separado de
//! `app.rs` só por tamanho — a paleta não conhece `Document` nem
//! nenhum outro estado do editor, só o catálogo e a busca.
//!
//! Busca aproximada com a crate `nucleo`: `CaseMatching::Ignore` +
//! `Normalization::Smart` já cobrem "sem diferenciar acentos nem
//! maiúsculas" (`Config::DEFAULT` também liga os dois, por padrão).
//!
//! Desde docs/decisions/0013-linha-de-comando.md, a mesma paleta
//! também serve de linha de comando: [`PaletteMode::Arguments`]
//! guarda o motor compartilhado de argumentos
//! ([`crate::command_line::CommandArgs`], também usado pela linha de
//! comando direta — docs/decisions/0014-linha-de-comando-direta.md),
//! mas a paleta **não sabe o que é um `ArgKind`** nem o que fazer com
//! o argumento — isso é decisão de `app.rs` (igual já é dono de
//! `PromptKind`/`confirm_prompt`), que entra/sai do modo
//! ([`Palette::enter_arguments`]/[`Palette::exit_arguments`]) de fora.

use ae_keys::CatalogEntry;
use nucleo::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};

use crate::command_line::CommandArgs;

/// O modo da paleta — busca por nome (lista visível, `query` é o que
/// foi digitado) ou argumentos de um comando já identificado (sem
/// lista; o `CommandArgs` é o que vai virar o argumento no `Enter`).
/// Ver o comentário do módulo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteMode {
    Search,
    Arguments(CommandArgs),
}

/// What `Enter` does with the chosen command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PalettePurpose {
    Run,
    /// `? Space`: says what it does, never runs it, so there are no
    /// arguments to type either.
    Explain,
}

pub struct Palette {
    pub purpose: PalettePurpose,
    pub query: String,
    pub selected: usize,
    mode: PaletteMode,
    all: Vec<CatalogEntry>,
    matcher: Matcher,
    /// Índices em `all`, na ordem de exibição atual — recalculados a
    /// cada tecla da busca (`rerank`).
    visible: Vec<usize>,
    /// How many of the first `visible` are there for being recent —
    /// only with an empty search.
    recent_shown: usize,
}

/// The order inside a group: by key, compared the way it reads — case
/// aside, so Shift's version follows the plain key — then, for the
/// commands without one, by name.
fn key_order(entry: &CatalogEntry) -> impl Ord + use<> {
    let keys: Vec<(String, usize)> = entry
        .keys
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let shown = if i == 0 && entry.ctrl {
                format!("Ctrl+{key}")
            } else {
                key.to_string()
            };
            let capitals = shown.chars().filter(|c| c.is_uppercase()).count();
            (shown.to_lowercase(), capitals)
        })
        .collect();
    (keys.is_empty(), keys, entry.name.clone())
}

impl Palette {
    /// `recent` é `App::recent_commands` (mais usado recentemente
    /// primeiro) — usada já na abertura, pra que a lista inicial (busca
    /// vazia) comece ordenada por recência. After those, the commands
    /// come by group and, inside each, by key.
    ///
    /// Pure objects ("the current line") are left out: they only
    /// complete a pending verb, so there's nothing for `Enter` to run.
    pub fn new(purpose: PalettePurpose, mut all: Vec<CatalogEntry>, recent: &[String]) -> Self {
        all.retain(|entry| entry.target.is_some());
        all.sort_by_cached_key(|entry| (entry.group.clone(), key_order(entry)));
        let mut palette = Palette {
            purpose,
            all,
            matcher: Matcher::new(Config::DEFAULT),
            query: String::new(),
            selected: 0,
            mode: PaletteMode::Search,
            visible: Vec::new(),
            recent_shown: 0,
        };
        palette.rerank(recent);
        palette
    }

    pub fn mode(&self) -> &PaletteMode {
        &self.mode
    }

    /// `(nome do comando, texto do argumento)`, só em
    /// `PaletteMode::Arguments`.
    pub fn argument_state(&self) -> Option<(&str, &str)> {
        match &self.mode {
            PaletteMode::Search => None,
            PaletteMode::Arguments(args) => Some((args.command_name(), args.arg_input())),
        }
    }

    /// O `CommandArgs` ativo, só em `PaletteMode::Arguments` — pra
    /// quem chama (`app.rs`) usar a assinatura/validação/completar
    /// compartilhados sem reconstruir o tipo a cada vez.
    pub fn arguments(&self) -> Option<&CommandArgs> {
        match &self.mode {
            PaletteMode::Search => None,
            PaletteMode::Arguments(args) => Some(args),
        }
    }

    /// A versão mutável de `arguments` — pra `App::active_arguments_mut`
    /// completar (`Tab`) ou recuperar do histórico (`Up`/`Down`) sem
    /// trocar de modo.
    pub fn arguments_mut(&mut self) -> Option<&mut CommandArgs> {
        match &mut self.mode {
            PaletteMode::Search => None,
            PaletteMode::Arguments(args) => Some(args),
        }
    }

    /// Entra em modo de argumentos pra `command_name` — quem chama
    /// (`app.rs`) já decidiu que este nome pede argumento; a paleta
    /// só guarda o texto. `arg_input` deixa o resto da linha já
    /// digitado entrar junto (ex.: completar o nome por `Tab` começa
    /// com `arg_input` vazio; terminar de digitar o espaço à mão
    /// entra com o que já tinha depois dele).
    pub fn enter_arguments(&mut self, command_name: String, arg_input: String) {
        self.mode = PaletteMode::Arguments(CommandArgs::new(command_name, arg_input));
    }

    /// Volta pro modo de busca, preservando o nome do comando como
    /// `query` — backspace no início do argumento (nada mais pra
    /// apagar ali) volta a editar o nome em vez de não fazer nada.
    fn exit_arguments(&mut self, recent: &[String]) {
        let PaletteMode::Arguments(args) = &self.mode else {
            return;
        };
        self.query = args.command_name().to_string();
        self.mode = PaletteMode::Search;
        self.rerank(recent);
    }

    pub fn push_char(&mut self, c: char, recent: &[String]) {
        match &mut self.mode {
            PaletteMode::Search => {
                self.query.push(c);
                self.rerank(recent);
            }
            PaletteMode::Arguments(args) => args.push_char(c),
        }
    }

    pub fn backspace(&mut self, recent: &[String]) {
        match &mut self.mode {
            PaletteMode::Search => {
                self.query.pop();
                self.rerank(recent);
                return;
            }
            PaletteMode::Arguments(args) => {
                if args.backspace() {
                    return;
                }
            }
        }
        self.exit_arguments(recent);
    }

    /// Move a seleção por `delta` posições (negativo = pra cima),
    /// dando a volta nas duas pontas — sem isso, `Down` na última linha
    /// ou `Up` na primeira não faria nada, o que não é o padrão usual
    /// de uma lista navegável por setas.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.visible.len() as isize;
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len);
        self.selected = next as usize;
    }

    /// How many commands are listed: the count a search narrows.
    pub fn total(&self) -> usize {
        self.all.len()
    }

    pub fn selected_entry(&self) -> Option<&CatalogEntry> {
        let &idx = self.visible.get(self.selected)?;
        self.all.get(idx)
    }

    /// As entradas visíveis agora, já na ordem de exibição — pra
    /// `ui::draw_palette` desenhar a lista sem conhecer `all`/`visible`.
    pub fn visible_entries(&self) -> impl Iterator<Item = &CatalogEntry> {
        self.visible.iter().map(move |&idx| &self.all[idx])
    }

    /// The catalog key of the section title to draw above the visible
    /// entry at `position`, if one starts there. A search has none: its
    /// order is how well each command matches.
    pub fn section_title_at(&self, position: usize) -> Option<String> {
        if !self.query.is_empty() {
            return None;
        }
        let section = |position: usize| {
            if position < self.recent_shown {
                return Some("recent");
            }
            let entry = &self.all[*self.visible.get(position)?];
            entry.group.as_ref().map(|group| group.name.as_str())
        };
        let name = section(position)?;
        let starts = position == 0 || section(position - 1) != Some(name);
        starts.then(|| format!("palette-group-{name}"))
    }

    /// Whether the row at `position` shows its area. Without a filter
    /// the section's title already says it, except in "recent", whose
    /// rows come from different areas; with one, there are no titles.
    pub fn shows_area_at(&self, position: usize) -> bool {
        !self.query.is_empty() || position < self.recent_shown
    }

    fn rerank(&mut self, recent: &[String]) {
        self.recent_shown = if self.query.is_empty() {
            let is_recent = |entry: &&CatalogEntry| recent.contains(&entry.name);
            self.all.iter().filter(is_recent).count()
        } else {
            0
        };
        self.visible = rank(&self.all, &self.query, recent, &mut self.matcher);
        self.selected = 0;
    }
}

/// A ordem de exibição: busca vazia mostra os mais usados
/// recentemente primeiro (`rank_by_recency`); busca não vazia filtra
/// pelo que bate (aproximado, no nome e na descrição) e ordena pelo
/// score, maior primeiro — empate quebrado pelo nome, pra ficar
/// determinístico mesmo quando dois comandos empatam no score.
fn rank(all: &[CatalogEntry], query: &str, recent: &[String], matcher: &mut Matcher) -> Vec<usize> {
    if query.is_empty() {
        return rank_by_recency(all, recent);
    }

    let pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut buf = Vec::new();
    let mut scored: Vec<(usize, u32)> = Vec::new();
    for (idx, entry) in all.iter().enumerate() {
        // nome, descrição e apelidos (docs/decisions/0013-linha-de-
        // comando.md) no mesmo texto buscado — um apelido é sinônimo
        // pra achar o comando, não só pra digitar sabendo o nome
        // dele de antemão.
        let haystack = format!(
            "{} {} {}",
            entry.description,
            entry.name,
            entry.aliases.join(" ")
        );
        if let Some(score) = pattern.score(Utf32Str::new(&haystack, &mut buf), matcher) {
            scored.push((idx, score));
        }
    }
    scored.sort_by(|&(a, score_a), &(b, score_b)| {
        // A name typed in full is that command, whatever else it is a
        // piece of ("undo" is in "redo everything undone" too).
        (all[b].name == query)
            .cmp(&(all[a].name == query))
            .then_with(|| score_b.cmp(&score_a))
            .then_with(|| all[a].name.cmp(&all[b].name))
    });
    scored.into_iter().map(|(idx, _)| idx).collect()
}

/// `recent` mais recente primeiro: cada nome aparece no máximo uma vez
/// (a primeira posição em que aparece em `recent`, que já é a mais
/// recente), seguido do resto do catálogo na ordem em que já chegou
/// (determinística — ver `Keymap::catalog`), sem repetir nenhum nome
/// já colocado na primeira parte.
fn rank_by_recency(all: &[CatalogEntry], recent: &[String]) -> Vec<usize> {
    let mut used = vec![false; all.len()];
    let mut ordered = Vec::with_capacity(all.len());
    for name in recent {
        if let Some(idx) = all.iter().position(|entry| &entry.name == name)
            && !used[idx]
        {
            used[idx] = true;
            ordered.push(idx);
        }
    }
    for (idx, was_used) in used.iter().enumerate() {
        if !was_used {
            ordered.push(idx);
        }
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, description: &str) -> CatalogEntry {
        entry_with_aliases(name, description, &[])
    }

    fn entry_with_aliases(name: &str, description: &str, aliases: &[&str]) -> CatalogEntry {
        CatalogEntry {
            name: name.to_string(),
            description: description.to_string(),
            keys: vec![ae_keys::Key::char('x')],
            ctrl: false,
            destructive: false,
            // Any runnable command will do: the palette lists only those.
            target: Some(ae_keys::CommandTarget::System(ae_keys::SystemAction::Save)),
            group: None,
            aliases: aliases.iter().map(|a| a.to_string()).collect(),
        }
    }

    /// The default keymap's whole catalog, as `App` passes it.
    fn default_palette(recent: &[&str]) -> Palette {
        let catalog = ae_translations::Catalog::load("en", None).0;
        let recent: Vec<String> = recent.iter().map(|name| name.to_string()).collect();
        let machine = ae_keys::Machine::new(&crate::load_key_system(), ae_keys::Layout::Qwerty);
        Palette::new(
            PalettePurpose::Run,
            machine.command_catalog(&catalog),
            &recent,
        )
    }

    /// Each section's title and the commands under it.
    fn sections(palette: &Palette) -> Vec<(String, Vec<&str>)> {
        let mut sections: Vec<(String, Vec<&str>)> = Vec::new();
        for (position, entry) in palette.visible_entries().enumerate() {
            if let Some(title) = palette.section_title_at(position) {
                sections.push((title, Vec::new()));
            }
            let (_, names) = sections.last_mut().expect("the first entry has a title");
            names.push(&entry.name);
        }
        sections
    }

    #[test]
    fn an_empty_search_groups_by_area_and_sorts_each_by_key() {
        let palette = default_palette(&[]);
        let sections = sections(&palette);
        let titles: Vec<&str> = sections.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "palette-group-movement",
                "palette-group-editing",
                "palette-group-selections",
                "palette-group-windows",
                "palette-group-buffers",
                "palette-group-history",
                "palette-group-system",
            ]
        );
        // * b, Ctrl+o, Ctrl+r, Ctrl+s, M-b, and no key.
        assert_eq!(
            sections[4].1,
            [
                "switch-buffer",
                "open-file",
                "reload-buffer",
                "save",
                "previous-buffer",
                "close-buffer",
            ]
        );
        // Commands without a key come last in their group, by name.
        let system = &sections[6].1;
        assert_eq!(system[system.len() - 2..], ["intro", "sponsor"]);
        // A motion made of a unit and a direction runs on its own.
        assert!(sections[0].1.contains(&"move-word-forward"));
    }

    #[test]
    fn recent_commands_open_the_list_in_a_section_of_their_own() {
        // "current-line" is an object: never listed, recent or not.
        let palette = default_palette(&["undo", "current-line", "save"]);
        let sections = sections(&palette);
        assert_eq!(
            sections[0],
            ("palette-group-recent".to_string(), vec!["undo", "save"])
        );
        let rest: Vec<&str> = sections[1..].iter().flat_map(|(_, n)| n.clone()).collect();
        assert!(!rest.contains(&"undo") && !rest.contains(&"save"));
    }

    #[test]
    fn only_the_recent_rows_and_a_search_show_the_area() {
        let mut palette = default_palette(&["undo", "save"]);
        assert!(palette.shows_area_at(0) && palette.shows_area_at(1));
        assert!(!palette.shows_area_at(2), "its section's title says it");
        palette.push_char('w', &[]);
        assert!((0..palette.visible_entries().count()).all(|n| palette.shows_area_at(n)));
    }

    #[test]
    fn a_search_has_no_sections() {
        let mut palette = default_palette(&["undo"]);
        palette.push_char('w', &[]);
        assert!(palette.visible_entries().count() > 1);
        assert_eq!(palette.section_title_at(0), None);
    }

    #[test]
    fn busca_vazia_com_recentes_mostra_eles_primeiro() {
        let catalog = vec![
            entry("save", "salvar"),
            entry("quit", "sair do editor"),
            entry("undo", "desfazer"),
        ];
        let recent = vec!["undo".to_string(), "quit".to_string()];
        let palette = Palette::new(PalettePurpose::Run, catalog, &recent);
        let names: Vec<&str> = palette
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["undo", "quit", "save"]);
    }

    #[test]
    fn busca_filtra_por_nome_ou_descricao_sem_acento_nem_maiuscula() {
        let catalog = vec![
            entry("checkpoint-blame", "autoria (histórico do arquivo)"),
            entry("quit", "sair do editor"),
        ];
        let mut palette = Palette::new(PalettePurpose::Run, catalog, &[]);
        palette.push_char('H', &[]);
        palette.push_char('I', &[]);
        palette.push_char('S', &[]);
        palette.push_char('T', &[]);
        palette.push_char('O', &[]);
        palette.push_char('R', &[]);
        palette.push_char('I', &[]);
        palette.push_char('C', &[]);
        palette.push_char('O', &[]);
        let names: Vec<&str> = palette
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["checkpoint-blame"]);
    }

    #[test]
    fn backspace_refaz_a_busca_a_partir_da_consulta_menor() {
        let catalog = vec![entry("save", "salvar"), entry("quit", "sair do editor")];
        let mut palette = Palette::new(PalettePurpose::Run, catalog, &[]);
        for c in "savz".chars() {
            palette.push_char(c, &[]); // "savz" não bate em nada
        }
        assert!(palette.visible_entries().next().is_none());
        palette.backspace(&[]); // volta pra "sav" — só "salvar" tem um 'v'
        let names: Vec<&str> = palette
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["save"]);
    }

    #[test]
    fn mover_selecao_da_a_volta_nas_duas_pontas() {
        let catalog = vec![entry("a", "a"), entry("b", "b"), entry("c", "c")];
        let mut palette = Palette::new(PalettePurpose::Run, catalog, &[]);
        assert_eq!(palette.selected, 0);
        palette.move_selection(-1);
        assert_eq!(palette.selected, 2);
        palette.move_selection(1);
        assert_eq!(palette.selected, 0);
    }

    #[test]
    fn selected_entry_acompanha_a_selecao() {
        let catalog = vec![entry("a", "a"), entry("b", "b")];
        let mut palette = Palette::new(PalettePurpose::Run, catalog, &[]);
        assert_eq!(palette.selected_entry().unwrap().name, "a");
        palette.move_selection(1);
        assert_eq!(palette.selected_entry().unwrap().name, "b");
    }

    #[test]
    fn busca_por_apelido_encontra_o_nome_real() {
        let catalog = vec![
            entry_with_aliases("save", "salvar", &["w"]),
            entry("quit", "sair do editor"),
        ];
        let mut palette = Palette::new(PalettePurpose::Run, catalog, &[]);
        palette.push_char('w', &[]);
        let names: Vec<&str> = palette
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["save"]);
    }

    #[test]
    fn entrar_em_modo_de_argumentos_guarda_nome_e_argumento() {
        let mut palette = Palette::new(
            PalettePurpose::Run,
            vec![entry("goto-line", "ir para uma linha")],
            &[],
        );
        assert_eq!(palette.mode(), &PaletteMode::Search);

        palette.enter_arguments("goto-line".to_string(), "4".to_string());
        assert_eq!(palette.argument_state(), Some(("goto-line", "4")));

        palette.push_char('2', &[]);
        assert_eq!(palette.argument_state(), Some(("goto-line", "42")));
    }

    #[test]
    fn backspace_no_inicio_do_argumento_volta_pra_busca_com_o_nome() {
        let catalog = vec![
            entry("goto-line", "ir para uma linha"),
            entry("save", "salvar"),
        ];
        let mut palette = Palette::new(PalettePurpose::Run, catalog, &[]);
        palette.enter_arguments("goto-line".to_string(), String::new());

        palette.backspace(&[]); // nada no argumento pra apagar — sai do modo
        assert_eq!(palette.mode(), &PaletteMode::Search);
        assert_eq!(palette.query, "goto-line");
        let names: Vec<&str> = palette
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, vec!["goto-line"]);
    }
}
