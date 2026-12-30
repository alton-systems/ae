//! A keymap: the TOML of a key system, parsed. Which keys exist is
//! data the caller passes in; this module only knows the format (the
//! one in use is specified in `crates/zigen/SPEC.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::Deserialize;

use crate::key::{Key, KeyCode};
use crate::machine::{
    Action, CatalogEntry, CommandTarget, ModalState, NAMED_ACTIONS, Object, SystemAction, Unit,
    Verb, all_command_names, plain_motion_for,
};

/// Erro ao carregar um keymap: TOML malformado, tecla, ação ou objeto
/// desconhecido.
#[derive(Debug)]
pub enum KeymapError {
    Toml(toml::de::Error),
    InvalidKey(String),
    UnknownAction(String),
    UnknownObject(String),
    /// `[aliases]` (docs/decisions/0013-linha-de-comando.md) points at
    /// a name that doesn't exist in `all_command_names()`.
    UnknownCommand(String),
    /// A chave de `[aliases]` já é um nome de comando existente —
    /// deixaria o nome ambíguo (o comando de verdade, ou o apelido?).
    AliasShadowsCommand(String),
    /// A prefix that opens itself, directly or through other prefixes:
    /// its keys would have no end to list.
    PrefixLoop(String),
}

/// English-only, for `tracing` logs and test assertions — never shown
/// to a user directly (docs/decisions/0016-i18n.md §2). A human-
/// facing render goes through [`KeymapError::catalog_key`]/
/// [`KeymapError::catalog_args`] instead.
impl fmt::Display for KeymapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeymapError::Toml(err) => write!(f, "malformed keymap: {err}"),
            KeymapError::InvalidKey(key) => write!(f, "invalid keymap key: {key:?}"),
            KeymapError::UnknownAction(name) => write!(f, "unknown keymap action: {name:?}"),
            KeymapError::UnknownObject(name) => {
                write!(f, "unknown keymap object: {name:?}")
            }
            KeymapError::UnknownCommand(name) => {
                write!(
                    f,
                    "[aliases] or [former-names] points at a command that doesn't exist: {name:?}"
                )
            }
            KeymapError::AliasShadowsCommand(name) => {
                write!(
                    f,
                    "[aliases] or [former-names] can't use {name:?}: already the name of an existing command"
                )
            }
            KeymapError::PrefixLoop(name) => write!(f, "prefix {name:?} opens itself"),
        }
    }
}

impl std::error::Error for KeymapError {}

impl From<toml::de::Error> for KeymapError {
    fn from(err: toml::de::Error) -> Self {
        KeymapError::Toml(err)
    }
}

impl KeymapError {
    /// The interface catalog key for this error
    /// (docs/decisions/0016-i18n.md §2) — paired with
    /// [`KeymapError::catalog_args`] by whichever call site renders
    /// this to a human (`ae --check-config`), instead of
    /// [`KeymapError`]'s own English-only `Display`.
    pub fn catalog_key(&self) -> &'static str {
        match self {
            KeymapError::Toml(_) => "keymap-error-toml",
            KeymapError::InvalidKey(_) => "keymap-error-invalid-key",
            KeymapError::UnknownAction(_) => "keymap-error-unknown-action",
            KeymapError::UnknownObject(_) => "keymap-error-unknown-object",
            KeymapError::UnknownCommand(_) => "keymap-error-unknown-command",
            KeymapError::AliasShadowsCommand(_) => "keymap-error-alias-shadows-command",
            KeymapError::PrefixLoop(_) => "keymap-error-prefix-loop",
        }
    }

    /// The Fluent placeables [`KeymapError::catalog_key`]'s message
    /// needs.
    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            KeymapError::Toml(err) => vec![("details", err.to_string().into())],
            KeymapError::InvalidKey(key) => vec![("key", key.clone().into())],
            KeymapError::UnknownAction(name) => vec![("name", name.clone().into())],
            KeymapError::UnknownObject(name) => vec![("name", name.clone().into())],
            KeymapError::UnknownCommand(name) => vec![("name", name.clone().into())],
            KeymapError::AliasShadowsCommand(name) => vec![("name", name.clone().into())],
            KeymapError::PrefixLoop(name) => vec![("name", name.clone().into())],
        }
    }
}

/// O que uma tecla faz em `[insert]`/`[visual]`/`[prefixes.*]`: uma
/// ação de verdade, uma troca de estado, a entrada num prefixo (que
/// consome mais uma tecla), num verbo (que espera um objeto) ou numa
/// unidade (que espera uma direção), ou repetir o último composto que
/// alterou o texto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Binding {
    Action(Action),
    EnterInsert,
    EnterVisual,
    EnterSequential,
    Prefix(String),
    Verb(Verb),
    Unit(Unit),
    Repeat,
    /// `explain-keys`: the keys that follow are explained, not run.
    ExplainKeys,
    /// `{ reserved = "reopen-window" }`: a key held for a command that
    /// isn't there yet. Pressing it only says so; the name describes it
    /// (`command-desc-<name>`) in the hint and in `? keys`, and it is
    /// never in the palette.
    Reserved(String),
}

/// What a key does inside the search-and-replace prompt — the two
/// fields (`[replace]`) or the step-through confirm step
/// (`[replace_step]`), docs/decisions/0017-search-and-replace.md §1.
/// Not an [`Action`]: the prompt isn't a modal state, and these names
/// only mean something while it's open, so they never enter the
/// palette's catalog. `Esc` (cancel), `Backspace` and typed characters
/// are fixed in `ae`, never table entries — the same reasoning as
/// `[review]`'s own `Esc`: a remap must never leave the
/// prompt with no way out or no way to type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReplaceAction {
    /// `[replace]`: focus the other field.
    NextField,
    PreviousField,
    /// `[replace]`: in the search field, move to the replacement; in
    /// the replacement field, replace every match.
    Confirm,
    /// `[replace]`: enter the step-through confirm step.
    Step,
    ToggleRegex,
    /// Smart → sensitive → insensitive.
    CycleCase,
    ToggleWholeWord,
    /// `[replace]`: recall an older / newer query from the per-project
    /// history.
    HistoryOlder,
    HistoryNewer,
    /// `[replace_step]`: accept the current match, go to the next one.
    Accept,
    /// `[replace_step]`: skip the current match, go to the next one.
    Skip,
    /// `[replace_step]`: move without deciding.
    NextMatch,
    PreviousMatch,
    /// `[replace_step]`: accept / skip every undecided match and apply.
    AcceptRest,
    SkipRest,
    /// `[replace_step]`: back to the fields.
    BackToFields,
}

impl ReplaceAction {
    pub const ALL: [ReplaceAction; 16] = [
        ReplaceAction::NextField,
        ReplaceAction::PreviousField,
        ReplaceAction::Confirm,
        ReplaceAction::Step,
        ReplaceAction::ToggleRegex,
        ReplaceAction::CycleCase,
        ReplaceAction::ToggleWholeWord,
        ReplaceAction::HistoryOlder,
        ReplaceAction::HistoryNewer,
        ReplaceAction::Accept,
        ReplaceAction::Skip,
        ReplaceAction::NextMatch,
        ReplaceAction::PreviousMatch,
        ReplaceAction::AcceptRest,
        ReplaceAction::SkipRest,
        ReplaceAction::BackToFields,
    ];

    /// The name used in `[replace]`/`[replace_step]`, and the
    /// `command-desc-<name>` catalog key of its which-key description.
    pub fn command_name(&self) -> &'static str {
        match self {
            ReplaceAction::NextField => "replace-next-field",
            ReplaceAction::PreviousField => "replace-previous-field",
            ReplaceAction::Confirm => "replace-confirm",
            ReplaceAction::Step => "replace-step",
            ReplaceAction::ToggleRegex => "replace-toggle-regex",
            ReplaceAction::CycleCase => "replace-cycle-case",
            ReplaceAction::ToggleWholeWord => "replace-toggle-whole-word",
            ReplaceAction::HistoryOlder => "replace-history-older",
            ReplaceAction::HistoryNewer => "replace-history-newer",
            ReplaceAction::Accept => "replace-accept",
            ReplaceAction::Skip => "replace-skip",
            ReplaceAction::NextMatch => "replace-next-match",
            ReplaceAction::PreviousMatch => "replace-previous-match",
            ReplaceAction::AcceptRest => "replace-accept-rest",
            ReplaceAction::SkipRest => "replace-skip-rest",
            ReplaceAction::BackToFields => "replace-back",
        }
    }

    /// `true` for the actions that belong in `[replace_step]`; the
    /// rest belong in `[replace]`. A name in the wrong table is a
    /// keymap error, not silently ignored.
    pub fn is_step(&self) -> bool {
        matches!(
            self,
            ReplaceAction::Accept
                | ReplaceAction::Skip
                | ReplaceAction::NextMatch
                | ReplaceAction::PreviousMatch
                | ReplaceAction::AcceptRest
                | ReplaceAction::SkipRest
                | ReplaceAction::BackToFields
        )
    }

    fn from_name(name: &str) -> Option<Self> {
        ReplaceAction::ALL
            .into_iter()
            .find(|action| action.command_name() == name)
    }
}

/// O que [`Keymap::review_resolution`] decidiu sobre uma tecla dentro
/// do estado `Review` — docs/decisions/0008-modo-de-revisao.md §4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyResolution {
    /// Resolvida — direto em `[review]`, ou por queda em `[visual]`
    /// (sem ser uma das ações bloqueadas).
    Found(Binding),
    /// A tecla resolveria, em `[visual]`, pra uma ação que não faz
    /// sentido num buffer somente leitura — bloqueada pelo **nome**
    /// da ação, não pela tecla.
    Blocked,
    /// Nem `[review]` nem `[visual]` têm nada pra esta tecla.
    None,
}

/// The tables are in order, by key or by name: their order says which of
/// several errors is told, and which of several keys is shown.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Keymap {
    pub insert: BTreeMap<Key, Binding>,
    pub visual: BTreeMap<Key, Binding>,
    /// `[universal]` (docs/decisions/0015-windows.md, amendment
    /// 2026-12-12): the Alt class, valid in every state that falls
    /// through to `Machine::universal` (Insert/Visual/Review — not
    /// Sequential). A full `Binding`, not just `Action`: it also opens
    /// prefixes.
    pub universal: BTreeMap<Key, Binding>,
    /// `[review]` (docs/decisions/0008-modo-de-revisao.md §4): a
    /// camada do estado `Review`, consultada **antes** de `visual` —
    /// ver [`Keymap::review_resolution`]. Só declara o que é novo
    /// (unidades "trecho"/"arquivo", aceitar, rejeitar); nunca uma
    /// cópia de `visual`.
    pub review: BTreeMap<Key, Binding>,
    /// `[replace]` and `[replace_step]` (docs/decisions/
    /// 0017-search-and-replace.md §1): the replace prompt's fields and
    /// its confirm step. Read by `ae` through
    /// `Machine::replace_action`, never by the modal state machine.
    pub replace: BTreeMap<Key, ReplaceAction>,
    pub replace_step: BTreeMap<Key, ReplaceAction>,
    pub prefixes: BTreeMap<String, BTreeMap<Key, Binding>>,
    /// Derivados do próprio `visual` (via
    /// `Action::as_horizontal_object`/`as_vertical_object`), não lidos
    /// de uma tabela `[objects.horizontal]`/`[objects.vertical]`
    /// separada — mudar a tecla de um movimento muda o objeto junto,
    /// sem precisar editar dois lugares. Ver `derive_movement_objects`.
    objects_horizontal: BTreeMap<Key, Object>,
    objects_vertical: BTreeMap<Key, Object>,
    objects_word: BTreeMap<Key, Object>,
    objects_paragraph: BTreeMap<Key, Object>,
    objects_whole: BTreeMap<Key, Object>,
    /// `[objects.line]`: the current line as an object of its own,
    /// besides the repeated verb (`d d`), which is grammar, not data.
    objects_line: BTreeMap<Key, Object>,
    /// `[objects.hunk]`/`[objects.file]` — a direção (`k`/`l`) que
    /// completa as unidades "trecho"/"arquivo" de `[review]`.
    objects_hunk: BTreeMap<Key, Object>,
    objects_file: BTreeMap<Key, Object>,
    /// `[aliases]` (docs/decisions/0013-linha-de-comando.md): alias →
    /// real name, a name from `all_command_names()`. A synonym for
    /// searching/typing in the command line — never replaces the
    /// name, which the palette always shows alongside it
    /// (`Keymap::catalog`, `CatalogEntry::aliases`).
    aliases: BTreeMap<String, String>,
    /// `[former-names]` (crates/zigen/SPEC.md §5.15): the names
    /// commands had before, which the command line still runs. Hidden:
    /// unlike an alias, the palette neither shows nor searches them.
    former_names: BTreeMap<String, String>,
    system: BTreeMap<Key, SystemAction>,
    /// `[explain]`: what the first key after `explain-keys` runs,
    /// instead of being explained.
    explain: BTreeMap<Key, SystemAction>,
    /// The keys of each prefix declared `{ action = ..., destructive =
    /// true }` (today only `@ z`, `history-delete`): the which-key hint
    /// and the palette show them apart, in the alarm colour. Keys in
    /// canonical qwerty, like every table.
    destructive_keys: BTreeMap<String, BTreeSet<Key>>,
    /// The keys that re-arm each prefix declared with `rearm = [...]`
    /// (docs/decisions/0018-multiple-selections.md §2, re-arm
    /// amendment) — a property of the prefix, wherever it is opened
    /// from. Keys in canonical qwerty, like every table.
    rearm_keys: BTreeMap<String, BTreeSet<Key>>,
    /// What each prefix declared with `selection = "..."` runs instead
    /// of opening, when a selection is active.
    on_selection: BTreeMap<String, Binding>,
}

impl Keymap {
    pub fn from_toml_str(source: &str) -> Result<Self, KeymapError> {
        let raw: RawKeymap = toml::from_str(source)?;
        raw.resolve()
    }

    pub(crate) fn objects_horizontal(&self) -> &BTreeMap<Key, Object> {
        &self.objects_horizontal
    }

    pub(crate) fn objects_vertical(&self) -> &BTreeMap<Key, Object> {
        &self.objects_vertical
    }

    pub(crate) fn objects_whole(&self) -> &BTreeMap<Key, Object> {
        &self.objects_whole
    }

    pub(crate) fn objects_line(&self) -> &BTreeMap<Key, Object> {
        &self.objects_line
    }

    pub(crate) fn objects_for_unit(&self, unit: Unit) -> &BTreeMap<Key, Object> {
        match unit {
            Unit::Word => &self.objects_word,
            Unit::Paragraph => &self.objects_paragraph,
            Unit::Hunk => &self.objects_hunk,
            Unit::File => &self.objects_file,
        }
    }

    /// O que a tecla `key` resolve dentro do estado `Review`
    /// (docs/decisions/0008-modo-de-revisao.md §4): `[review]` é
    /// consultada **primeiro**; se não houver nada lá, cai no
    /// `[visual]` já resolvido — exceto se isso resolver pra um verbo
    /// (apagar/copiar/recortar), `start-selection`, `select-all`,
    /// `paste` ou `repeat`, bloqueados **por nome de ação, não por
    /// tecla física**: um `keymap.toml` que remapeia o verbo "apagar"
    /// pra outra tecla continua bloqueado em `Review`, porque é o
    /// nome do comando resolvido que importa, nunca qual tecla o
    /// usuário escolheu pra ele.
    pub(crate) fn review_resolution(&self, key: &Key) -> KeyResolution {
        if let Some(binding) = self.review.get(key) {
            return KeyResolution::Found(binding.clone());
        }
        match self.visual.get(key) {
            None => KeyResolution::None,
            Some(binding) if self.blocked_in_review(binding) => KeyResolution::Blocked,
            Some(binding) => KeyResolution::Found(binding.clone()),
        }
    }

    /// What `[review]` refuses to fall through to: every verb,
    /// `repeat`, the selection actions — `start-selection`,
    /// `select-all`, and the multi-cursor ones
    /// (docs/decisions/0018-multiple-selections.md §2) — `paste`, the
    /// other edits ([`Action::is_edit`]), and a prefix whose every
    /// binding is one of these (the `|` prefix).
    pub(crate) fn blocked_in_review(&self, binding: &Binding) -> bool {
        match binding {
            Binding::Verb(_) | Binding::Repeat => true,
            Binding::Action(action) => {
                matches!(
                    action,
                    Action::StartSelection | Action::SelectAll | Action::Paste
                ) || action.is_multi_cursor()
                    || action.is_edit()
            }
            Binding::Prefix(name) => self.prefixes.get(name).is_some_and(|bindings| {
                !bindings.is_empty()
                    && bindings
                        .values()
                        .all(|binding| self.blocked_in_review(binding))
            }),
            _ => false,
        }
    }

    /// Whether prefix `name` re-arms after some of its keys.
    #[cfg(test)]
    pub(crate) fn is_repeating_prefix(&self, name: &str) -> bool {
        self.rearm_keys.contains_key(name)
    }

    /// Whether `key`, run inside prefix `name`, re-arms it.
    /// What the prefix `name` runs instead of opening, with a selection
    /// active.
    pub(crate) fn on_selection(&self, name: &str) -> Option<&Binding> {
        self.on_selection.get(name)
    }

    pub(crate) fn rearms(&self, name: &str, key: Key) -> bool {
        self.rearm_keys
            .get(name)
            .is_some_and(|keys| keys.contains(&key))
    }

    /// As teclas e descrições de `[review]` — a dica which-key
    /// persistente do estado `Review` (ver
    /// `Machine::review_hint`).
    pub(crate) fn hint_for_review(&self, catalog: &ae_translations::Catalog) -> Vec<(Key, String)> {
        self.review
            .iter()
            .map(|(key, binding)| (*key, self.describe_binding(binding, catalog)))
            .collect()
    }

    /// The keys and descriptions of `[replace_step]` — the persistent
    /// which-key hint of the replace prompt's confirm step
    /// (`Machine::replace_step_hint`).
    pub(crate) fn hint_for_replace_step(
        &self,
        catalog: &ae_translations::Catalog,
    ) -> Vec<(Key, String)> {
        self.replace_step
            .iter()
            .map(|(key, action)| (*key, self.describe(action.command_name(), catalog)))
            .collect()
    }

    /// The command `key` runs right after `explain-keys`, from
    /// `[explain]`.
    pub(crate) fn explain_action(&self, key: &Key) -> Option<SystemAction> {
        self.explain.get(key).copied()
    }

    /// The keys and descriptions of `[explain]`.
    pub(crate) fn hint_for_explain(
        &self,
        catalog: &ae_translations::Catalog,
    ) -> Vec<(Key, String)> {
        self.explain
            .iter()
            .map(|(key, action)| (*key, self.describe(action.command_name(), catalog)))
            .collect()
    }

    /// The key that starts explaining, for the hint's title.
    pub(crate) fn key_for_explain(&self) -> Option<Key> {
        [&self.visual, &self.universal]
            .into_iter()
            .flatten()
            .filter(|(_, binding)| **binding == Binding::ExplainKeys)
            .map(|(key, _)| *key)
            .min_by_key(Key::to_string)
    }

    /// The object `key` is on its own after a verb: a move, the whole
    /// file or the line. A unit isn't one yet, and the verb doubled is
    /// grammar, not data.
    pub(crate) fn plain_object(&self, key: &Key) -> Option<Object> {
        self.objects_horizontal
            .get(key)
            .or_else(|| self.objects_vertical.get(key))
            .or_else(|| self.objects_whole.get(key))
            .or_else(|| self.objects_line.get(key))
            .copied()
    }

    /// The other commands of the prefix that binds `command`, each with
    /// its whole path of keys, sorted by it.
    pub(crate) fn commands_beside(&self, command: &str) -> Vec<(&'static str, Vec<Key>)> {
        let name_of = |binding: &Binding| match binding {
            Binding::Action(action) => action.command_name(),
            _ => None,
        };
        let mut beside: Vec<_> = self
            .prefixes
            .iter()
            .filter(|(_, bindings)| bindings.values().any(|b| name_of(b) == Some(command)))
            .filter_map(|(prefix, bindings)| Some((self.keys_for_prefix(prefix)?, bindings)))
            .flat_map(|(path, bindings)| {
                bindings.iter().filter_map(move |(key, binding)| {
                    let name = name_of(binding).filter(|name| *name != command)?;
                    Some((name, [path.as_slice(), &[*key]].concat()))
                })
            })
            .collect();
        beside.sort_by_key(|(_, keys)| render_keys(keys));
        beside
    }

    /// O comando da classe sistema (Ctrl + tecla) ligado a `key`, se
    /// houver um em `[system]` que resolva direto (não um prefixo).
    pub(crate) fn system_action(&self, key: &Key) -> Option<SystemAction> {
        self.system.get(key).copied()
    }

    /// Whether `key` inside prefix `name` is marked destructive.
    pub(crate) fn is_destructive(&self, name: &str, key: Key) -> bool {
        self.destructive_keys
            .get(name)
            .is_some_and(|keys| keys.contains(&key))
    }

    /// The keys that open prefix `name`, for the title of its which-key
    /// hint: one key, or several when it lives inside another prefix.
    pub(crate) fn keys_for_prefix(&self, name: &str) -> Option<Vec<Key>> {
        // `[visual]` first, so a prefix bound in both (the split prefix:
        // "/" and "M-/") shows its bare key; then `[universal]`, for a
        // prefix only an Alt chord opens.
        self.prefix_path(&self.visual, name)
            .or_else(|| self.prefix_path(&self.universal, name))
    }

    /// The shortest way from `bindings` to prefix `name`, through other
    /// prefixes if need be. Ends because no prefix opens itself
    /// ([`KeymapError::PrefixLoop`]).
    fn prefix_path(&self, bindings: &BTreeMap<Key, Binding>, name: &str) -> Option<Vec<Key>> {
        bindings
            .iter()
            .filter_map(|(key, binding)| {
                let Binding::Prefix(opened) = binding else {
                    return None;
                };
                let mut path = vec![*key];
                if opened != name {
                    path.extend(self.prefix_path(self.prefixes.get(opened)?, name)?);
                }
                Some(path)
            })
            .min_by_key(|path| (path.len(), render_keys(path)))
    }

    /// A tecla que inicia o verbo `verb` em `[visual]` (`d`, `c`, `x`).
    pub(crate) fn key_for_verb(&self, verb: Verb) -> Option<Key> {
        self.visual
            .iter()
            .find(|(_, binding)| matches!(binding, Binding::Verb(v) if *v == verb))
            .map(|(key, _)| *key)
    }

    /// A tecla que inicia a unidade `unit` em `[visual]` (`w`, `W`).
    pub(crate) fn key_for_unit(&self, unit: Unit) -> Option<Key> {
        self.visual
            .iter()
            .find(|(_, binding)| matches!(binding, Binding::Unit(u) if *u == unit))
            .map(|(key, _)| *key)
    }

    /// Descrição curta de um nome de comando (ação, verbo, unidade,
    /// prefixo ou objeto) — usada nas dicas da barra de status. Busca
    /// a chave `command-desc-<nome>` em `catalog`
    /// (docs/decisions/0016-i18n.md §2); o próprio nome, se o catálogo
    /// não tiver essa chave (nunca o literal `"command-desc-<nome>"`,
    /// que `Catalog::get` devolveria sem este fallback — ex.: um
    /// prefixo que o keymap.toml do usuário renomeou pra algo sem
    /// tradução nenhuma).
    pub(crate) fn describe(&self, name: &str, catalog: &ae_translations::Catalog) -> String {
        let key = format!("command-desc-{name}");
        let described = catalog.get(&key);
        if described == key {
            name.to_string()
        } else {
            described
        }
    }

    /// What a reserved key (`Binding::Reserved`) will do, marked as not
    /// there yet.
    pub(crate) fn describe_reserved(
        &self,
        name: &str,
        catalog: &ae_translations::Catalog,
    ) -> String {
        let does = self.describe(name, catalog);
        ae_translations::tr!(catalog, "key-reserved-desc", "does" => does)
    }

    /// As teclas válidas e suas descrições para um prefixo pendente
    /// (`g`, líder) — para a dica da barra de status.
    /// The action `key` runs inside prefix `name`, if it is a plain
    /// action binding.
    pub(crate) fn prefix_action(&self, name: &str, key: Key) -> Option<Action> {
        match self.prefixes.get(name)?.get(&key)? {
            Binding::Action(action) => Some(*action),
            _ => None,
        }
    }

    /// Whether prefix `name` binds any key to a window number.
    pub(crate) fn prefix_binds_window_number(&self, name: &str) -> bool {
        self.prefixes.get(name).is_some_and(|bindings| {
            bindings.values().any(
                |binding| matches!(binding, Binding::Action(action) if action.is_window_number()),
            )
        })
    }

    pub(crate) fn hint_for_prefix(
        &self,
        name: &str,
        catalog: &ae_translations::Catalog,
    ) -> Vec<(Key, String)> {
        let Some(bindings) = self.prefixes.get(name) else {
            return Vec::new();
        };
        bindings
            .iter()
            .map(|(key, binding)| (*key, self.describe_binding(binding, catalog)))
            .collect()
    }

    /// As teclas válidas e suas descrições para uma unidade pendente
    /// (`w`, `W`, sozinha ou depois de um verbo).
    pub(crate) fn hint_for_unit(
        &self,
        unit: Unit,
        catalog: &ae_translations::Catalog,
    ) -> Vec<(Key, String)> {
        self.objects_for_unit(unit)
            .iter()
            .map(|(key, object)| (*key, self.describe(object.command_name(), catalog)))
            .collect()
    }

    /// As teclas válidas e suas descrições para um verbo pendente (`d`,
    /// `c`, `x`) — os objetos horizontais, verticais e o arquivo
    /// inteiro, mais as unidades (que continuam pendentes, esperando
    /// uma direção).
    pub(crate) fn hint_for_verb(&self, catalog: &ae_translations::Catalog) -> Vec<(Key, String)> {
        self.objects_horizontal
            .iter()
            .chain(self.objects_vertical.iter())
            .chain(self.objects_whole.iter())
            .chain(self.objects_line.iter())
            .map(|(key, object)| (*key, self.describe(object.command_name(), catalog)))
            .chain(
                self.visual
                    .iter()
                    .filter_map(|(key, binding)| match binding {
                        Binding::Unit(unit) => {
                            Some((*key, self.describe(unit.command_name(), catalog)))
                        }
                        _ => None,
                    }),
            )
            .collect()
    }

    fn describe_binding(&self, binding: &Binding, catalog: &ae_translations::Catalog) -> String {
        match binding {
            Binding::Action(action) => self.describe(action.command_name().unwrap_or("?"), catalog),
            Binding::EnterInsert => self.describe("enter-insert", catalog),
            Binding::EnterVisual => self.describe("enter-visual", catalog),
            Binding::EnterSequential => self.describe("enter-sequential", catalog),
            Binding::Prefix(name) => self.describe(name, catalog),
            Binding::Verb(verb) => self.describe(verb.command_name(), catalog),
            Binding::Unit(unit) => self.describe(unit.command_name(), catalog),
            Binding::Repeat => self.describe("repeat", catalog),
            Binding::ExplainKeys => self.describe("explain-keys", catalog),
            Binding::Reserved(name) => self.describe_reserved(name, catalog),
        }
    }

    /// The command palette's catalog — see
    /// [`crate::machine::Machine::command_catalog`], which is what
    /// exposes this outside the crate (after translating keys to the
    /// physical layout). **Every** [`all_command_names`] name — the
    /// source of truth for "which commands exist" now that
    /// descriptions no longer live in a `[commands]` table of the
    /// keymap (docs/decisions/0016-i18n.md §2); already excludes the
    /// prefixes themselves (`go`, `leader`, `time` — docs/keys.md,
    /// "Prefixos não aparecem como itens") by construction — not just
    /// the ones reachable by key: a command with no shortcut (by
    /// nature, or because the user's keymap removed the only binding
    /// it had) stays in the list, just with an empty `keys`. `catalog`
    /// (the parameter — the interface catalog, not to be confused with
    /// this method) translates each name into a description.
    ///
    /// Builds a name → shortcut map from the keymap itself first
    /// (`shortcut_map`: the raw list is sorted and deduplicated before
    /// becoming a map), then walks `all_command_names()` looking each
    /// one up in that map — never the other way around, which would
    /// leave out any name with no key at all. **Filtered by `state`**
    /// since ADR 0008 §4: names that only exist in `[review]` (and in
    /// the "hunk"/"file" units) only get in when `state` is `Review` —
    /// outside it there is no hunk for those actions to act on. Names
    /// also reachable through `[visual]`/system/`[prefixes.*]`
    /// (global — e.g. `goto-hunk`, in `[prefixes.go]`) keep showing up
    /// in any state.
    ///
    /// The groups aren't the keymap's: `Machine::command_catalog` fills
    /// them in.
    pub(crate) fn catalog(
        &self,
        state: ModalState,
        catalog: &ae_translations::Catalog,
    ) -> Vec<CatalogEntry> {
        let mut raw = self.global_shortcuts();
        let global_names: BTreeSet<String> = raw.iter().map(|entry| entry.0.clone()).collect();

        let review_raw = self.review_shortcuts();
        let review_only_names: BTreeSet<String> = review_raw
            .iter()
            .map(|entry| entry.0.clone())
            .filter(|name| !global_names.contains(name))
            .collect();

        if state == ModalState::Review {
            raw.extend(review_raw);
        }
        let shortcuts = shortcut_map(raw);

        let mut names = all_command_names();
        names.retain(|name| state == ModalState::Review || !review_only_names.contains(*name));
        names.sort_unstable();

        names
            .into_iter()
            .map(|name| {
                let (keys, ctrl, destructive) = shortcuts.get(name).cloned().unwrap_or_default();
                CatalogEntry {
                    name: name.to_string(),
                    description: self.describe(name, catalog),
                    keys,
                    ctrl,
                    destructive,
                    target: command_target(name),
                    group: None,
                    aliases: self.aliases_for(name),
                }
            })
            .collect()
    }

    /// Every way to reach a command outside `[review]`.
    fn global_shortcuts(&self) -> Vec<RawCatalogEntry> {
        let mut raw = Vec::new();
        collect_modal_catalog(&self.visual, &[], self, &mut raw);
        collect_object_catalog(self, &mut raw);
        collect_system_catalog(self, &mut raw);
        collect_modal_catalog(&self.universal, &[], self, &mut raw);
        raw
    }

    /// Every way to reach a command through `[review]`.
    fn review_shortcuts(&self) -> Vec<RawCatalogEntry> {
        let mut raw = Vec::new();
        collect_modal_catalog(&self.review, &[], self, &mut raw);
        collect_review_object_catalog(self, &mut raw);
        raw
    }

    /// Every way the keys reach `command` from `state`, sorted, and
    /// whether the first key takes Ctrl. [`Keymap::catalog`] keeps only
    /// one of them.
    pub(crate) fn shortcuts_of(&self, command: &str, state: ModalState) -> Vec<(Vec<Key>, bool)> {
        let mut raw = self.global_shortcuts();
        if state == ModalState::Review {
            raw.extend(self.review_shortcuts());
        }
        let mut found: Vec<_> = raw
            .into_iter()
            .filter(|(name, ..)| name == command)
            .map(|(_, keys, ctrl, _)| (keys, ctrl))
            .collect();
        found.sort_by_key(|(keys, ctrl)| (*ctrl, render_keys(keys)));
        found.dedup();
        found
    }

    /// The command `typed` names: through `[aliases]`, then
    /// `[former-names]`, or `typed` itself (a command's own name
    /// included). The command line (`ae`) resolves a typed name with it
    /// before anything else, and never needs to know which it was.
    pub(crate) fn resolve_alias<'a>(&'a self, typed: &'a str) -> &'a str {
        self.aliases
            .get(typed)
            .or_else(|| self.former_names.get(typed))
            .map_or(typed, String::as_str)
    }

    /// Os apelidos de `[aliases]` que apontam pra `name`, ordenados —
    /// usado por `catalog` pra preencher `CatalogEntry::aliases`.
    fn aliases_for(&self, name: &str) -> Vec<String> {
        let mut found: Vec<&String> = self
            .aliases
            .iter()
            .filter(|(_, target)| target.as_str() == name)
            .map(|(alias, _)| alias)
            .collect();
        found.sort();
        found.into_iter().cloned().collect()
    }
}

/// Uma entrada crua do catálogo da paleta, antes de alfabetizar e
/// deduplicar — nome, teclas (em qwerty canônico), se a primeira é
/// Ctrl, se é destrutivo. Ver [`Keymap::catalog`].
type RawCatalogEntry = (String, Vec<Key>, bool, bool);

/// Percorre `[visual]` (ou um `[prefixes.*]`, recursivamente)
/// coletando todo comando alcançável a partir do Visual, com a
/// sequência de teclas que o alcança a partir de `prefix` (vazio na
/// chamada de topo). Verbos e unidades entram como o próprio comando
/// (`delete`, `word`, ...) — nunca recursa nos objetos que completam
/// o composto (ver [`collect_object_catalog`] pra esses). A única
/// exceção em que uma unidade *sozinha* produz um comando diferente de
/// si mesma é a direção que a completa (`w ;` → `move-word-forward`),
/// resolvida abaixo via `plain_motion_for` — a mesma conversão que
/// `Machine::resolve_pending` já faz em tempo de tecla.
fn collect_modal_catalog(
    bindings: &BTreeMap<Key, Binding>,
    prefix: &[Key],
    keymap: &Keymap,
    out: &mut Vec<RawCatalogEntry>,
) {
    collect_modal_catalog_in(bindings, None, prefix, keymap, out);
}

/// [`collect_modal_catalog`], knowing which prefix `bindings` is
/// (`None` at the top), so a destructive key is marked as such.
fn collect_modal_catalog_in(
    bindings: &BTreeMap<Key, Binding>,
    prefix_name: Option<&str>,
    prefix: &[Key],
    keymap: &Keymap,
    out: &mut Vec<RawCatalogEntry>,
) {
    for (key, binding) in bindings {
        let mut keys = prefix.to_vec();
        keys.push(*key);
        match binding {
            Binding::Action(action) => {
                if let Some(name) = action.command_name() {
                    let destructive =
                        prefix_name.is_some_and(|prefix| keymap.is_destructive(prefix, *key));
                    out.push((name.to_string(), keys, false, destructive));
                }
            }
            Binding::EnterInsert => out.push(("enter-insert".to_string(), keys, false, false)),
            Binding::EnterSequential => {
                out.push(("enter-sequential".to_string(), keys, false, false))
            }
            Binding::Repeat => out.push(("repeat".to_string(), keys, false, false)),
            Binding::ExplainKeys => {
                for (first, action) in &keymap.explain {
                    let path = [keys.as_slice(), &[*first]].concat();
                    out.push((action.command_name().to_string(), path, false, false));
                }
                out.push(("explain-keys".to_string(), keys, false, false));
            }
            // Só existe em [insert] (M-SPC -> enter-visual) no keymap
            // padrão — nunca alcançável a partir de [visual]/
            // [prefixes.*], que é tudo que esta função percorre; fica
            // como salvaguarda caso um keymap.toml bizarro ligue
            // "enter-visual" direto num prefixo do Visual.
            Binding::EnterVisual => {}
            Binding::Verb(verb) => {
                out.push((verb.command_name().to_string(), keys, false, false));
            }
            Binding::Unit(unit) => {
                out.push((unit.command_name().to_string(), keys.clone(), false, false));
                for (direction, object) in keymap.objects_for_unit(*unit) {
                    if let Some(action) = plain_motion_for(*object)
                        && let Some(name) = action.command_name()
                    {
                        let mut compound = keys.clone();
                        compound.push(*direction);
                        out.push((name.to_string(), compound, false, false));
                    }
                }
            }
            Binding::Prefix(name) => {
                if let Some(sub) = keymap.prefixes.get(name) {
                    collect_modal_catalog_in(sub, Some(name), &keys, keymap, out);
                }
            }
            // Not a command yet: nothing to list.
            Binding::Reserved(_) => {}
        }
    }
}

/// Os nomes de **objeto** (`char-left`, `whole-buffer`, `word-forward`,
/// ...) direto das tabelas `[objects.*]` — a mesma tecla de um
/// movimento já capturado por [`collect_modal_catalog`] (ex.: `j` é
/// `move-left` sozinho e `char-left` como objeto de um verbo), só que
/// com o nome e a tecla que fazem sentido quando um verbo já está
/// pendente.
fn collect_object_catalog(keymap: &Keymap, out: &mut Vec<RawCatalogEntry>) {
    let tables = [
        keymap.objects_horizontal(),
        keymap.objects_vertical(),
        keymap.objects_whole(),
        keymap.objects_line(),
        keymap.objects_for_unit(Unit::Word),
        keymap.objects_for_unit(Unit::Paragraph),
    ];
    for table in tables {
        for (key, object) in table {
            out.push((object.command_name().to_string(), vec![*key], false, false));
        }
    }
}

/// Como [`collect_object_catalog`], só que pras unidades exclusivas
/// de `[review]` ("trecho"/"arquivo") — nunca misturado ao catálogo
/// global, porque essas direções só fazem sentido com o estado
/// `Review` (ADR 0008 §4).
fn collect_review_object_catalog(keymap: &Keymap, out: &mut Vec<RawCatalogEntry>) {
    let tables = [
        keymap.objects_for_unit(Unit::Hunk),
        keymap.objects_for_unit(Unit::File),
    ];
    for table in tables {
        for (key, object) in table {
            out.push((object.command_name().to_string(), vec![*key], false, false));
        }
    }
}

/// The system class (`[system]`): always one Ctrl key.
fn collect_system_catalog(keymap: &Keymap, out: &mut Vec<RawCatalogEntry>) {
    for (key, action) in &keymap.system {
        out.push((action.command_name().to_string(), vec![*key], true, false));
    }
}

/// Um atalho por comando: ordena por (nome, teclas
/// renderizadas) e mantém só a primeira ocorrência de cada nome —
/// alguns comandos têm mais de um caminho até eles no keymap padrão
/// (`move-buffer-start` por `L` e por `g g`; `enter-insert` por `RET` e
/// por `M-SPC`), e a paleta mostra só um atalho por item. A Ctrl key
/// that isn't a character (`Ctrl+Enter`) comes last: without the Kitty
/// protocol it never arrives, so it isn't the one to teach. Critério
/// arbitrário mas estável — o keymap não declara um atalho "canônico",
/// e qualquer escolha fixa serve, desde que não mude de uma chamada
/// pra outra (o que quebraria os snapshots da paleta em `ae`).
/// Um nome ausente do mapa resultante (não deduplicado aqui, por
/// construção) significa "sem atalho nenhum" — `Keymap::catalog` lê
/// isso como `(Vec::new(), false, false)`.
fn shortcut_map(mut raw: Vec<RawCatalogEntry>) -> BTreeMap<String, (Vec<Key>, bool, bool)> {
    raw.sort_by(|a, b| {
        let needs_kitty = |entry: &RawCatalogEntry| {
            entry.2 && !matches!(entry.1.first(), Some(key) if matches!(key.code, KeyCode::Char(_)))
        };
        a.0.cmp(&b.0)
            .then_with(|| needs_kitty(a).cmp(&needs_kitty(b)))
            .then_with(|| render_keys(&a.1).cmp(&render_keys(&b.1)))
    });
    let mut map: BTreeMap<String, (Vec<Key>, bool, bool)> = BTreeMap::new();
    for (name, keys, ctrl, destructive) in raw {
        match map.get(&name) {
            None => {
                map.insert(name, (keys, ctrl, destructive));
            }
            // A plain key shows rather than its Alt form, which says
            // the same from any state: "y", not "alt+y".
            Some((shown, ..)) if is_alt_form_of(shown, &keys) => {
                map.insert(name, (keys, ctrl, destructive));
            }
            Some(_) => {}
        }
    }
    map
}

/// Whether `alt` is `plain` with Alt on its first key.
fn is_alt_form_of(alt: &[Key], plain: &[Key]) -> bool {
    match (alt.split_first(), plain.split_first()) {
        (Some((alt_first, alt_rest)), Some((plain_first, plain_rest))) => {
            alt_first.alt
                && !plain_first.alt
                && Key {
                    alt: false,
                    ..*alt_first
                } == *plain_first
                && alt_rest == plain_rest
        }
        _ => false,
    }
}

fn render_keys(keys: &[Key]) -> String {
    keys.iter()
        .map(Key::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

/// O alvo de execução direta (sem tecla nenhuma) de `name`, se houver
/// um — ver `CatalogEntry::target`. Pura busca por vocabulário:
/// reaproveita os mesmos `parse_*` que interpretam o keymap em TOML,
/// então um nome só resolve aqui se for um dos nomes que o keymap já
/// reconheceria como ação, verbo, unidade ou comando de sistema —
/// nunca por estar (ou não) ligado a alguma tecla agora, o que é
/// exatamente o que permite continuar resolvendo mesmo depois do
/// usuário remover a única tecla de um comando (`chave = false`,
/// docs/config.md). Nomes de objeto puro (`char-left`, `whole-buffer`,
/// `current-line`, ...) não batem com nenhum desses vocabulários —
/// devolvem `None` de propósito, por não terem execução autônoma
/// coerente fora de um verbo pendente (ver `Keymap::catalog`).
pub(crate) fn command_target(name: &str) -> Option<CommandTarget> {
    if let Ok(action) = parse_system_action(name) {
        return Some(CommandTarget::System(action));
    }
    if let Ok(action) = parse_action(name) {
        return Some(CommandTarget::Modal(Binding::Action(action)));
    }
    if let Ok(verb) = parse_verb(name) {
        return Some(CommandTarget::Modal(Binding::Verb(verb)));
    }
    if let Ok(unit) = parse_unit(name) {
        return Some(CommandTarget::Modal(Binding::Unit(unit)));
    }
    // The motions a unit and a direction compose ("w ;" is
    // `move-word-forward`): not names a keymap can bind, but still
    // commands that run on their own.
    if let Some(action) = NAMED_ACTIONS
        .iter()
        .find(|action| action.command_name() == Some(name))
    {
        return Some(CommandTarget::Modal(Binding::Action(*action)));
    }
    match name {
        "enter-insert" => Some(CommandTarget::Modal(Binding::EnterInsert)),
        "enter-visual" => Some(CommandTarget::Modal(Binding::EnterVisual)),
        "enter-sequential" => Some(CommandTarget::Modal(Binding::EnterSequential)),
        "repeat" => Some(CommandTarget::Modal(Binding::Repeat)),
        "explain-keys" => Some(CommandTarget::Modal(Binding::ExplainKeys)),
        _ => None,
    }
}

/// `deny_unknown_fields`: um atalho com campos de mais de uma forma
/// ao mesmo tempo (ex.: `{ prefix = "go", verb = "delete" }`) é um
/// erro de verdade, não um dos dois campos lido e o outro ignorado
/// em silêncio — `#[serde(untagged)]` tenta cada variante em ordem,
/// e sem isto a primeira que bater parcialmente venceria, mascarando
/// um `keymap.toml` malformado (ADR 0007-configuracao-em-camadas.md,
/// revisão do PR).
#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum RawBinding {
    Named(String),
    Prefix {
        prefix: String,
        /// `rearm = ["k", ...]` (docs/decisions/0018-multiple-selections.md
        /// §2, re-arm amendment): after one of these keys runs, the
        /// prefix stays armed, and while re-armed only these keys stay
        /// in it — any other key disarms it and runs as usual. The
        /// first key after the prefix still sees its whole table.
        #[serde(default)]
        rearm: Vec<String>,
        /// `selection = "evaluate-selection"`: with a selection active,
        /// the key runs this command instead of opening the prefix, the
        /// way a verb acts on the selection at once.
        #[serde(default)]
        selection: Option<String>,
    },
    Verb {
        verb: String,
    },
    Unit {
        unit: String,
    },
    /// `{ action = "history-delete", destructive = true }`: a command
    /// marked destructive. In a prefix table, the which-key hint and
    /// the palette show it apart, in the alarm colour.
    Detailed {
        action: String,
        #[serde(default)]
        destructive: bool,
    },
    /// `{ reserved = "reopen-window" }`: see [`Binding::Reserved`].
    Reserved {
        reserved: String,
    },
}

#[derive(Debug, Default, Deserialize)]
struct RawKeymap {
    #[serde(default)]
    insert: BTreeMap<String, RawBinding>,
    #[serde(default)]
    visual: BTreeMap<String, RawBinding>,
    /// `[review]` — docs/decisions/0008-modo-de-revisao.md §4.
    #[serde(default)]
    review: BTreeMap<String, RawBinding>,
    /// `[universal]` — docs/decisions/0015-windows.md, amendment
    /// 2026-12-12/i3 amendment.
    #[serde(default)]
    universal: BTreeMap<String, RawBinding>,
    /// `[replace]`/`[replace_step]` — docs/decisions/
    /// 0017-search-and-replace.md §1.
    #[serde(default)]
    replace: BTreeMap<String, String>,
    #[serde(default)]
    replace_step: BTreeMap<String, String>,
    #[serde(default)]
    prefixes: BTreeMap<String, BTreeMap<String, RawBinding>>,
    #[serde(default)]
    objects: RawObjects,
    #[serde(default)]
    aliases: BTreeMap<String, String>,
    /// `[former-names]`: former name → command, for names a command
    /// had before. See [`Keymap::resolve_alias`].
    #[serde(default, rename = "former-names")]
    former_names: BTreeMap<String, String>,
    /// `[system]`: Ctrl + key, straight to a command name. (The old
    /// `[system_prefixes]` table, `Ctrl+t`, is gone: the history keys
    /// moved to `[prefixes.time]`, `@`. A leftover one is ignored here
    /// and warned about by `ae-config`.)
    #[serde(default)]
    system: BTreeMap<String, String>,
    /// `[explain]`: the first key after `explain-keys`, straight to a
    /// command name of the system class.
    #[serde(default)]
    explain: BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
struct RawObjects {
    #[serde(default)]
    word: BTreeMap<String, String>,
    #[serde(default)]
    paragraph: BTreeMap<String, String>,
    #[serde(default)]
    whole: BTreeMap<String, String>,
    #[serde(default)]
    line: BTreeMap<String, String>,
    /// `[objects.hunk]`/`[objects.file]` — direção que completa as
    /// unidades de `[review]` (ADR 0008 §4).
    #[serde(default)]
    hunk: BTreeMap<String, String>,
    #[serde(default)]
    file: BTreeMap<String, String>,
}

impl RawKeymap {
    fn resolve(self) -> Result<Keymap, KeymapError> {
        let mut rearm_keys: BTreeMap<String, BTreeSet<Key>> = BTreeMap::new();
        let mut on_selection: BTreeMap<String, Binding> = BTreeMap::new();
        for binding in [&self.insert, &self.visual, &self.review, &self.universal]
            .into_iter()
            .chain(self.prefixes.values())
            .flat_map(BTreeMap::values)
        {
            if let RawBinding::Prefix {
                prefix,
                selection: Some(command),
                ..
            } = binding
            {
                let action = parse_modal_or_system_action(command)?;
                on_selection.insert(prefix.clone(), Binding::Action(action));
            }
            if let RawBinding::Prefix { prefix, rearm, .. } = binding
                && !rearm.is_empty()
            {
                let keys = rearm_keys.entry(prefix.clone()).or_default();
                for spec in rearm {
                    keys.insert(parse_key(spec)?);
                }
            }
        }
        let visual = resolve_bindings(self.visual)?;
        let (objects_horizontal, objects_vertical) = derive_movement_objects(&visual);
        let mut destructive_keys: BTreeMap<String, BTreeSet<Key>> = BTreeMap::new();
        for (name, bindings) in &self.prefixes {
            for (spec, binding) in bindings {
                if let RawBinding::Detailed {
                    destructive: true, ..
                } = binding
                {
                    destructive_keys
                        .entry(name.clone())
                        .or_default()
                        .insert(parse_key(spec)?);
                }
            }
        }
        let prefixes = self
            .prefixes
            .into_iter()
            .map(|(name, bindings)| Ok((name, resolve_bindings(bindings)?)))
            .collect::<Result<_, KeymapError>>()?;
        refuse_prefix_loops(&prefixes)?;
        let system = resolve_system(self.system)?;
        let explain = resolve_system(self.explain)?;
        validate_aliases(&self.aliases)?;
        validate_aliases(&self.former_names)?;
        Ok(Keymap {
            insert: resolve_bindings(self.insert)?,
            visual,
            review: resolve_bindings(self.review)?,
            universal: resolve_bindings(self.universal)?,
            replace: resolve_replace_table(self.replace, false)?,
            replace_step: resolve_replace_table(self.replace_step, true)?,
            prefixes,
            objects_horizontal,
            objects_vertical,
            objects_word: resolve_objects(self.objects.word)?,
            objects_paragraph: resolve_objects(self.objects.paragraph)?,
            objects_whole: resolve_objects(self.objects.whole)?,
            objects_line: resolve_objects(self.objects.line)?,
            objects_hunk: resolve_objects(self.objects.hunk)?,
            objects_file: resolve_objects(self.objects.file)?,
            aliases: self.aliases,
            former_names: self.former_names,
            system,
            explain,
            destructive_keys,
            rearm_keys,
            on_selection,
        })
    }
}

/// A prefix may open another one (`# q`), but never, however far down,
/// itself: the palette lists every key sequence, and one like that has
/// no end.
fn refuse_prefix_loops(
    prefixes: &BTreeMap<String, BTreeMap<Key, Binding>>,
) -> Result<(), KeymapError> {
    fn visit<'a>(
        name: &'a str,
        prefixes: &'a BTreeMap<String, BTreeMap<Key, Binding>>,
        path: &mut Vec<&'a str>,
    ) -> Result<(), KeymapError> {
        if path.contains(&name) {
            return Err(KeymapError::PrefixLoop(name.to_string()));
        }
        path.push(name);
        for binding in prefixes.get(name).into_iter().flat_map(BTreeMap::values) {
            if let Binding::Prefix(next) = binding {
                visit(next, prefixes, path)?;
            }
        }
        path.pop();
        Ok(())
    }
    prefixes
        .keys()
        .try_for_each(|name| visit(name, prefixes, &mut Vec::new()))
}

/// `[aliases]` (docs/decisions/0013-linha-de-comando.md): each key
/// can't already be an existing command name (it would be ambiguous —
/// the real command, or the alias?), and each value needs to point at
/// a name that exists. [`all_command_names`] is the source of valid
/// names (docs/decisions/0016-i18n.md §2) — derived from the code's
/// own actions/verbs/units/objects/system actions, no longer from a
/// `[commands]` table of the keymap.
fn validate_aliases(aliases: &BTreeMap<String, String>) -> Result<(), KeymapError> {
    let commands: BTreeSet<&str> = all_command_names().into_iter().collect();
    for (alias, target) in aliases {
        if commands.contains(alias.as_str()) {
            return Err(KeymapError::AliasShadowsCommand(alias.clone()));
        }
        if !commands.contains(target.as_str()) {
            return Err(KeymapError::UnknownCommand(target.clone()));
        }
    }
    Ok(())
}

/// Deriva os objetos horizontais e verticais direto das ações já
/// ligadas em `[visual]`, em vez de ler uma tabela separada: cada
/// movimento (`Action::as_horizontal_object`/`as_vertical_object`) diz
/// a que eixo pertence, e a tecla que já move o cursor assim também
/// vale como objeto de um verbo. Mudar a tecla de um movimento no
/// `[visual]` do TOML muda o objeto correspondente automaticamente —
/// não há como os dois ficarem fora de sincronia.
fn derive_movement_objects(
    visual: &BTreeMap<Key, Binding>,
) -> (BTreeMap<Key, Object>, BTreeMap<Key, Object>) {
    let mut horizontal = BTreeMap::new();
    let mut vertical = BTreeMap::new();
    for (key, binding) in visual {
        let Binding::Action(action) = binding else {
            continue;
        };
        if let Some(object) = action.as_horizontal_object() {
            horizontal.insert(*key, object);
        }
        if let Some(object) = action.as_vertical_object() {
            vertical.insert(*key, object);
        }
    }
    (horizontal, vertical)
}

fn resolve_bindings(
    raw: BTreeMap<String, RawBinding>,
) -> Result<BTreeMap<Key, Binding>, KeymapError> {
    raw.into_iter()
        .map(|(key_spec, raw_binding)| {
            let key = parse_key(&key_spec)?;
            let binding = match raw_binding {
                RawBinding::Prefix { prefix, .. } => Binding::Prefix(prefix),
                RawBinding::Verb { verb } => Binding::Verb(parse_verb(&verb)?),
                RawBinding::Unit { unit } => Binding::Unit(parse_unit(&unit)?),
                RawBinding::Named(name) => match name.as_str() {
                    "enter-insert" => Binding::EnterInsert,
                    "enter-visual" => Binding::EnterVisual,
                    "enter-sequential" => Binding::EnterSequential,
                    "repeat" => Binding::Repeat,
                    "explain-keys" => Binding::ExplainKeys,
                    _ => Binding::Action(parse_modal_or_system_action(&name)?),
                },
                RawBinding::Detailed { action, .. } => {
                    Binding::Action(parse_modal_or_system_action(&action)?)
                }
                RawBinding::Reserved { reserved } => Binding::Reserved(reserved),
            };
            Ok((key, binding))
        })
        .collect()
}

/// `[replace]` (`step == false`) or `[replace_step]` (`step == true`):
/// each value must be a [`ReplaceAction`] name that belongs in that
/// table ([`ReplaceAction::is_step`]).
fn resolve_replace_table(
    raw: BTreeMap<String, String>,
    step: bool,
) -> Result<BTreeMap<Key, ReplaceAction>, KeymapError> {
    raw.into_iter()
        .map(|(key_spec, name)| {
            let key = parse_key(&key_spec)?;
            let action = ReplaceAction::from_name(&name)
                .filter(|action| action.is_step() == step)
                .ok_or_else(|| KeymapError::UnknownAction(name.clone()))?;
            Ok((key, action))
        })
        .collect()
}

fn resolve_objects(raw: BTreeMap<String, String>) -> Result<BTreeMap<Key, Object>, KeymapError> {
    raw.into_iter()
        .map(|(key_spec, object_name)| {
            let key = parse_key(&key_spec)?;
            let object = parse_object(&object_name)?;
            Ok((key, object))
        })
        .collect()
}

/// `[system]` and `[explain]`: each key straight to a [`SystemAction`].
fn resolve_system(
    raw: BTreeMap<String, String>,
) -> Result<BTreeMap<Key, SystemAction>, KeymapError> {
    raw.into_iter()
        .map(|(key_spec, name)| Ok((parse_key(&key_spec)?, parse_system_action(&name)?)))
        .collect()
}

/// A command name in a modal table (`[visual]`, `[prefixes.*]`, ...):
/// a modal [`Action`], or a [`SystemAction`] wrapped in
/// [`Action::System`] — the history keys live in `[prefixes.time]`
/// (`@`), a modal prefix, while staying system commands.
fn parse_modal_or_system_action(name: &str) -> Result<Action, KeymapError> {
    parse_action(name).or_else(|err| {
        parse_system_action(name)
            .map(Action::System)
            .map_err(|_| err)
    })
}

fn parse_key(spec: &str) -> Result<Key, KeymapError> {
    Key::from_str(spec).map_err(|_| KeymapError::InvalidKey(spec.to_string()))
}

fn parse_verb(name: &str) -> Result<Verb, KeymapError> {
    Ok(match name {
        "delete" => Verb::Delete,
        "copy" => Verb::Copy,
        "cut" => Verb::Cut,
        _ => return Err(KeymapError::UnknownAction(name.to_string())),
    })
}

fn parse_system_action(name: &str) -> Result<SystemAction, KeymapError> {
    Ok(match name {
        "save" => SystemAction::Save,
        "quit" => SystemAction::Quit,
        "open-file" => SystemAction::OpenFile,
        "close-buffer" => SystemAction::CloseBuffer,
        "reload-buffer" => SystemAction::ReloadBuffer,
        "checkpoint-new" => SystemAction::CheckpointNew,
        "list-checkpoints" => SystemAction::ListCheckpoints,
        "checkpoint-diff" => SystemAction::CheckpointDiff,
        "checkpoint-restore" => SystemAction::CheckpointRestore,
        "checkpoint-blame" => SystemAction::CheckpointBlame,
        "history-delete" => SystemAction::HistoryDelete,
        "list-messages" => SystemAction::ListMessages,
        "review-open" => SystemAction::ReviewOpen,
        "list-hunks" => SystemAction::ListHunks,
        "sponsor" => SystemAction::Sponsor,
        "scratch" => SystemAction::Scratch,
        "intro" => SystemAction::Intro,
        "config" => SystemAction::Config,
        "help" => SystemAction::Help,
        "help-command" => SystemAction::HelpCommand,
        "list-lists" => SystemAction::ListLists,
        "list-windows" => SystemAction::ListWindows,
        "dismiss-notifications" => SystemAction::DismissNotifications,
        "do-not-disturb" => SystemAction::DoNotDisturb,
        "go-to-agent" => SystemAction::GoToAgent,
        _ => return Err(KeymapError::UnknownAction(name.to_string())),
    })
}

fn parse_unit(name: &str) -> Result<Unit, KeymapError> {
    Ok(match name {
        "word" => Unit::Word,
        "paragraph" => Unit::Paragraph,
        "hunk" => Unit::Hunk,
        "file" => Unit::File,
        _ => return Err(KeymapError::UnknownAction(name.to_string())),
    })
}

fn parse_object(name: &str) -> Result<Object, KeymapError> {
    Ok(match name {
        "char-left" => Object::CharLeft,
        "char-right" => Object::CharRight,
        "line-start" => Object::LineStart,
        "line-end" => Object::LineEnd,
        "line-down" => Object::LineDown,
        "line-up" => Object::LineUp,
        "buffer-end" => Object::BufferEnd,
        "buffer-start" => Object::BufferStart,
        "word-backward" => Object::WordBackward,
        "word-forward" => Object::WordForward,
        "paragraph-forward" => Object::ParagraphForward,
        "paragraph-backward" => Object::ParagraphBackward,
        "current-line" => Object::CurrentLine,
        "whole-buffer" => Object::WholeBuffer,
        "hunk-forward" => Object::HunkForward,
        "hunk-backward" => Object::HunkBackward,
        "file-forward" => Object::FileForward,
        "file-backward" => Object::FileBackward,
        _ => return Err(KeymapError::UnknownObject(name.to_string())),
    })
}

fn parse_action(name: &str) -> Result<Action, KeymapError> {
    Ok(match name {
        "move-left" => Action::MoveLeft,
        "move-right" => Action::MoveRight,
        "move-up" => Action::MoveUp,
        "move-down" => Action::MoveDown,
        "move-line-start" => Action::MoveLineStart,
        "move-line-end" => Action::MoveLineEnd,
        "move-buffer-start" => Action::MoveBufferStart,
        "move-buffer-end" => Action::MoveBufferEnd,
        "undo" => Action::Undo,
        "search" => Action::PromptSearch,
        "goto-line" => Action::PromptGotoLine,
        "replace" => Action::PromptReplace,
        // Nomes descontinuados (docs/decisions/0013-linha-de-
        // comando.md) — continuam resolvendo, pra não quebrar um
        // `keymap.toml` já escrito; `keymap_layer::load_keymap` avisa
        // (não erro) quando um dos dois aparece no arquivo do
        // usuário.
        "prompt-search" => Action::PromptSearch,
        "prompt-goto-line" => Action::PromptGotoLine,
        "start-selection" => Action::StartSelection,
        "select-all" => Action::SelectAll,
        "paste" => Action::Paste,
        "list-commands" => Action::ListCommands,
        "open-command-line" => Action::OpenCommandLine,
        "review-accept" => Action::ReviewAccept,
        "review-reject" => Action::ReviewReject,
        "goto-hunk" => Action::GotoHunk,
        "toggle-wrap" => Action::ToggleWrap,
        "evaluate-expression" => Action::EvaluateExpression,
        "evaluate-buffer" => Action::EvaluateBuffer,
        "evaluate-selection" => Action::EvaluateSelection,
        "switch-buffer" => Action::SwitchBuffer,
        "list-buffers" => Action::ListBuffers,
        "focus-window-left" => Action::FocusWindowLeft,
        "focus-window-right" => Action::FocusWindowRight,
        "focus-window-down" => Action::FocusWindowDown,
        "focus-window-up" => Action::FocusWindowUp,
        "split-left" => Action::SplitLeft,
        "split-right" => Action::SplitRight,
        "split-below" => Action::SplitBelow,
        "split-above" => Action::SplitAbove,
        "close-window" => Action::CloseWindow,
        "close-window-left" => Action::CloseWindowLeft,
        "close-window-right" => Action::CloseWindowRight,
        "close-window-down" => Action::CloseWindowDown,
        "close-window-up" => Action::CloseWindowUp,
        "only-window" => Action::OnlyWindow,
        "equalize-windows" => Action::EqualizeWindows,
        "grow-window" => Action::GrowWindow,
        "shrink-window" => Action::ShrinkWindow,
        "zoom-window" => Action::ZoomWindow,
        "toggle-split-axis" => Action::ToggleSplitAxis,
        "scratchpad-show" => Action::ScratchpadShow,
        "scratchpad-send" => Action::ScratchpadSend,
        "scratchpad-return" => Action::ScratchpadReturn,
        "resize-shrink-width" => Action::ResizeShrinkWidth,
        "resize-grow-width" => Action::ResizeGrowWidth,
        "resize-grow-height" => Action::ResizeGrowHeight,
        "resize-shrink-height" => Action::ResizeShrinkHeight,
        "add-cursor-below" => Action::AddCursorBelow,
        "add-cursor-above" => Action::AddCursorAbove,
        "select-next-occurrence" => Action::SelectNextOccurrence,
        "rotate-primary-forward" => Action::RotatePrimaryForward,
        "rotate-primary-backward" => Action::RotatePrimaryBackward,
        "remove-primary-selection" => Action::RemovePrimarySelection,
        "keep-primary-selection" => Action::KeepPrimarySelection,
        "select-matches" => Action::SelectMatches,
        "keep-matching-selections" => Action::KeepMatchingSelections,
        "remove-matching-selections" => Action::RemoveMatchingSelections,
        "select-all-occurrences" => Action::SelectAllOccurrences,
        "split-selections-into-lines" => Action::SplitSelectionsIntoLines,
        "undo-to-saved" => Action::UndoToSaved,
        "redo" => Action::Redo,
        "redo-all" => Action::RedoAll,
        "search-next" => Action::SearchNext,
        "search-previous" => Action::SearchPrevious,
        "move-line-down" => Action::MoveLineDown,
        "move-line-up" => Action::MoveLineUp,
        "open-line-below" => Action::OpenLineBelow,
        "open-line-above" => Action::OpenLineAbove,
        "half-page-down" => Action::HalfPageDown,
        "half-page-up" => Action::HalfPageUp,
        "page-down" => Action::PageDown,
        "page-up" => Action::PageUp,
        "review-accept-rest" => Action::ReviewAcceptRest,
        "review-reject-rest" => Action::ReviewRejectRest,
        "invert-selections" => Action::InvertSelections,
        _ => {
            let number = |names: &[&str]| {
                let index = names.iter().position(|candidate| *candidate == name)?;
                Some(index as u8 + 1)
            };
            if let Some(n) = number(&crate::machine::CLOSE_WINDOW_NUMBER_NAMES) {
                Action::CloseWindowNumber(n)
            } else if let Some(n) = number(&crate::machine::FOCUS_WINDOW_NUMBER_NAMES) {
                Action::FocusWindowNumber(n)
            } else {
                return Err(KeymapError::UnknownAction(name.to_string()));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zigen_keymap() -> Keymap {
        Keymap::from_toml_str(zigen::KEYMAP).expect("zigen's keymap is valid")
    }

    /// The embedded English catalog, no override — every test that
    /// needs a `&ae_translations::Catalog` to call `describe`/`catalog` uses
    /// this one.
    fn english_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    /// Only one error is told: the first by key, not by a `HashMap`'s
    /// order.
    #[test]
    fn of_several_errors_the_first_keys_is_told() {
        let lines = |line: fn(char) -> String| -> String { ('a'..='h').rev().map(line).collect() };
        for (source, told) in [
            (
                "[visual]\n".to_string() + &lines(|c| format!("{c} = \"no-{c}\"\n")),
                "no-a",
            ),
            (
                "[aliases]\n".to_string() + &lines(|c| format!("{c} = \"no-{c}\"\n")),
                "no-a",
            ),
            (
                lines(|c| format!("[prefixes.{c}]\nx = {{ prefix = \"{c}\" }}\n")),
                "\"a\"",
            ),
        ] {
            let error = Keymap::from_toml_str(&source).unwrap_err().to_string();
            assert!(error.contains(told), "{error}");
        }
    }

    #[test]
    fn of_several_keys_the_first_is_shown() {
        let binds = |to: &str| -> String {
            let keys = ('a'..='h').rev();
            keys.map(|c| format!("{c} = {to}\n")).collect()
        };
        let keymap = |to: &str| Keymap::from_toml_str(&format!("[visual]\n{}", binds(to))).unwrap();
        let first = Some(Key::char('a'));
        assert_eq!(
            keymap("{ verb = \"delete\" }").key_for_verb(Verb::Delete),
            first
        );
        assert_eq!(
            keymap("{ unit = \"word\" }").key_for_unit(Unit::Word),
            first
        );
    }

    /// Of two keys that say what a prefix does with a selection, the last.
    #[test]
    fn a_prefix_opened_by_several_keys_does_one_thing_with_a_selection() {
        let runs = [
            "save",
            "redo",
            "undo-to-saved",
            "redo-all",
            "select-all",
            "paste",
        ];
        let keys = ('a'..='f')
            .zip(runs)
            .map(|(key, runs)| format!("{key} = {{ prefix = \"p\", selection = \"{runs}\" }}\n"));
        let source = "[visual]\n".to_string() + &keys.collect::<String>();
        let keymap = Keymap::from_toml_str(&source).unwrap();
        assert_eq!(
            keymap.on_selection("p"),
            Some(&Binding::Action(Action::Paste))
        );
    }

    /// Exhaustive error coverage (docs/decisions/0016-i18n.md §5):
    /// one sample per `KeymapError` variant, each resolving to a real
    /// key in `en.ftl`. The inner exhaustive match (no `_` arm) is
    /// the guard — a new variant fails to compile here until it's
    /// added to `samples` and given a key in the catalog.
    #[test]
    fn every_keymap_error_variant_resolves_to_a_key_in_english() {
        let toml_err = toml::from_str::<toml::Value>("bad = [").unwrap_err();
        let samples: Vec<KeymapError> = vec![
            KeymapError::Toml(toml_err),
            KeymapError::InvalidKey("x".to_string()),
            KeymapError::UnknownAction("x".to_string()),
            KeymapError::UnknownObject("x".to_string()),
            KeymapError::UnknownCommand("x".to_string()),
            KeymapError::AliasShadowsCommand("x".to_string()),
            KeymapError::PrefixLoop("x".to_string()),
        ];
        fn exhaustive(err: &KeymapError) {
            match err {
                KeymapError::Toml(_)
                | KeymapError::InvalidKey(_)
                | KeymapError::UnknownAction(_)
                | KeymapError::UnknownObject(_)
                | KeymapError::UnknownCommand(_)
                | KeymapError::AliasShadowsCommand(_)
                | KeymapError::PrefixLoop(_) => {}
            }
        }

        let catalog = english_catalog();
        for err in &samples {
            exhaustive(err);
            let key = err.catalog_key();
            assert_ne!(
                catalog.get(key),
                key,
                "missing english catalog entry for {key:?}"
            );
        }
    }

    #[test]
    fn carrega_o_keymap_padrao_embutido() {
        let keymap = zigen_keymap();
        assert_eq!(
            keymap.visual.get(&Key::char('j')),
            Some(&Binding::Action(Action::MoveLeft))
        );
        assert_eq!(
            keymap.visual.get(&Key::char('d')),
            Some(&Binding::Verb(Verb::Delete))
        );
        assert_eq!(
            keymap.visual.get(&Key::char('w')),
            Some(&Binding::Unit(Unit::Word))
        );
        assert_eq!(
            keymap.visual.get(&Key::char('W')),
            Some(&Binding::Unit(Unit::Paragraph))
        );
        assert_eq!(
            keymap.visual.get(&Key::char('p')),
            Some(&Binding::Prefix("page".to_string())),
            "the paragraph unit is 'W' (Shift+w); 'p' is the page"
        );
        assert_eq!(
            keymap.visual.get(&Key::char('g')),
            Some(&Binding::Prefix("go".to_string()))
        );
        assert_eq!(keymap.visual.get(&Key::char('.')), Some(&Binding::Repeat));

        let go = keymap.prefixes.get("go").expect("prefixo go");
        assert_eq!(
            go.get(&Key::char('g')),
            Some(&Binding::Action(Action::MoveBufferStart))
        );

        let leader = keymap.prefixes.get("leader").expect("prefixo leader");
        assert_eq!(leader.get(&Key::char(' ')), Some(&Binding::EnterSequential));

        assert_eq!(
            keymap.objects_horizontal().get(&Key::char(';')),
            Some(&Object::CharRight)
        );
        assert_eq!(
            keymap.objects_vertical().get(&Key::char('k')),
            Some(&Object::LineDown)
        );
        assert_eq!(
            keymap.objects_whole().get(&Key::char('a')),
            Some(&Object::WholeBuffer)
        );
        assert_eq!(
            keymap.objects_for_unit(Unit::Word).get(&Key::char(';')),
            Some(&Object::WordForward)
        );
    }

    /// docs/decisions/0014-linha-de-comando-direta.md, split-key
    /// amendment — `>` abre a linha de comando direta, com a
    /// descrição certa no catálogo de interface
    /// (`command-desc-open-command-line`, docs/decisions/
    /// 0016-i18n.md §2).
    #[test]
    fn greater_than_opens_the_direct_command_line() {
        // docs/decisions/0014-linha-de-comando-direta.md, split-key
        // amendment: ">" replaces "/", which moved to the "split"
        // prefix (docs/decisions/0015-windows.md).
        let keymap = zigen_keymap();
        assert_eq!(
            keymap.visual.get(&Key::char('>')),
            Some(&Binding::Action(Action::OpenCommandLine))
        );

        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());
        let entry = catalog
            .iter()
            .find(|entry| entry.name == "open-command-line")
            .expect("open-command-line no catálogo");
        assert_eq!(entry.keys, vec![Key::char('>')]);
        assert_eq!(entry.description, "command line");
    }

    #[test]
    fn rejeita_tecla_invalida() {
        let err = Keymap::from_toml_str(
            r#"[visual]
"M-"  = "move-left"
"#,
        )
        .unwrap_err();
        assert!(matches!(err, KeymapError::InvalidKey(_)));
    }

    #[test]
    fn rejeita_atalho_com_campos_misturados() {
        // `{ prefix = "go", verb = "delete" }` não é nem um prefixo
        // puro nem um verbo puro — `deny_unknown_fields` faz isto
        // virar um erro de TOML, em vez de silenciosamente bater
        // com a primeira variante (`Prefix`) e descartar `verb`.
        let err = Keymap::from_toml_str(
            r#"[visual]
g = { prefix = "go", verb = "delete" }
"#,
        )
        .unwrap_err();
        assert!(matches!(err, KeymapError::Toml(_)));
    }

    #[test]
    fn rejeita_acao_desconhecida() {
        let err = Keymap::from_toml_str(
            r#"[visual]
j = "voar"
"#,
        )
        .unwrap_err();
        assert!(matches!(err, KeymapError::UnknownAction(_)));
    }

    #[test]
    fn rejeita_objeto_desconhecido() {
        let err = Keymap::from_toml_str(
            r#"[objects.word]
j = "voar"
"#,
        )
        .unwrap_err();
        assert!(matches!(err, KeymapError::UnknownObject(_)));
    }

    #[test]
    fn describe_cai_no_proprio_nome_sem_descricao() {
        let keymap = zigen_keymap();
        let catalog = english_catalog();
        assert_eq!(keymap.describe("inexistente", &catalog), "inexistente");
        assert_eq!(keymap.describe("delete", &catalog), "delete");
    }

    #[test]
    fn objetos_horizontais_e_verticais_sao_derivados_do_visual() {
        // Nenhuma tabela [objects.horizontal]/[objects.vertical] é
        // lida — os objetos vêm das próprias ações de movimento já
        // ligadas em [visual]. Trocar a tecla de um movimento muda o
        // objeto correspondente automaticamente, sem editar dois
        // lugares.
        let keymap = Keymap::from_toml_str(
            r#"[visual]
x = "move-right"
y = "move-down"
"#,
        )
        .unwrap();

        assert_eq!(
            keymap.objects_horizontal().get(&Key::char('x')),
            Some(&Object::CharRight)
        );
        assert_eq!(
            keymap.objects_vertical().get(&Key::char('y')),
            Some(&Object::LineDown)
        );
        // a tecla de qualquer outro keymap não aparece aqui.
        assert_eq!(keymap.objects_horizontal().get(&Key::char(';')), None);
    }

    #[test]
    fn remapear_um_movimento_no_toml_remapeia_o_objeto_junto() {
        // O mesmo movimento (mover à direita), ligado a uma tecla
        // diferente da do default.toml: o objeto segue a tecla nova.
        let padrao = zigen_keymap();
        assert_eq!(
            padrao.objects_horizontal().get(&Key::char('z')),
            None,
            "'z' não deveria significar nada no keymap padrão"
        );

        let remapeado = Keymap::from_toml_str(
            r#"[visual]
z = "move-right"
"#,
        )
        .unwrap();
        assert_eq!(
            remapeado.objects_horizontal().get(&Key::char('z')),
            Some(&Object::CharRight)
        );
    }

    #[test]
    fn classe_sistema_no_keymap_padrao() {
        let keymap = zigen_keymap();
        assert_eq!(
            keymap.system_action(&Key::char('s')),
            Some(SystemAction::Save)
        );
        assert_eq!(
            keymap.system_action(&Key::char('q')),
            Some(SystemAction::Quit)
        );
        assert_eq!(
            keymap.system_action(&Key::char('o')),
            Some(SystemAction::OpenFile)
        );
        assert_eq!(
            keymap.system_action(&Key::enter()),
            Some(SystemAction::Save)
        );
        // Switching buffers is Alt+b and "* b"; closing one has no key.
        assert_eq!(keymap.system_action(&Key::char('b')), None);
        assert_eq!(keymap.system_action(&Key::char('k')), None);
        assert_eq!(
            keymap.system_action(&Key::char('r')),
            Some(SystemAction::ReloadBuffer)
        );
        assert_eq!(keymap.system_action(&Key::char('z')), None);
    }

    #[test]
    fn catalogo_inclui_acao_direta_verbo_unidade_e_prefixo_resolvido() {
        let keymap = zigen_keymap();
        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());

        let find = |name: &str| catalog.iter().find(|entry| entry.name == name);

        let move_left = find("move-left").expect("move-left no catálogo");
        assert_eq!(move_left.keys, vec![Key::char('j')]);
        assert!(!move_left.ctrl);
        assert_eq!(move_left.description, "previous character");

        let delete = find("delete").expect("delete (verbo) no catálogo");
        assert_eq!(delete.keys, vec![Key::char('d')]);

        let word = find("word").expect("word (unidade) no catálogo");
        assert_eq!(word.keys, vec![Key::char('w')]);

        // "g -" resolvido recursivamente através do prefixo "go".
        let goto_line = find("goto-line").expect("goto-line no catálogo");
        assert_eq!(goto_line.keys, vec![Key::char('g'), Key::char('-')]);

        // unidade sozinha + direção: "w ;" alcança move-word-forward,
        // não listado em [visual] nem em nenhum [prefixes.*] — só
        // através da resolução de unidade (`plain_motion_for`).
        let word_forward = find("move-word-forward").expect("move-word-forward no catálogo");
        assert_eq!(word_forward.keys, vec![Key::char('w'), Key::char(';')]);
    }

    #[test]
    fn catalogo_nao_inclui_prefixos_mas_inclui_todo_objeto_puro() {
        // "Prefixos não aparecem como itens" (docs/keys.md) continua
        // valendo — mas a revisão do PR #30 pede TODO nome de comando
        // (`all_command_names`, desde a ADR 0016 §2), não só os
        // alcançáveis por tecla sozinha: os nomes de objeto (só
        // completam um verbo já pendente) agora aparecem, com o
        // atalho que a própria tabela [objects.*] declara (mesma
        // tecla de um movimento, só que no papel de objeto) — exceto
        // "current-line", que não tem tabela nenhuma (é "o verbo
        // repetido"), então aparece sem atalho.
        let keymap = zigen_keymap();
        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());
        let find = |name: &str| catalog.iter().find(|entry| entry.name == name);
        let names: Vec<&str> = catalog.iter().map(|entry| entry.name.as_str()).collect();

        for prefix in ["go", "leader", "time", "split"] {
            assert!(!names.contains(&prefix), "{prefix} não deveria aparecer");
        }

        let char_left = find("char-left").expect("char-left deveria aparecer");
        assert_eq!(char_left.keys, vec![Key::char('j')]);
        assert!(char_left.target.is_none());

        let line_start = find("line-start").expect("line-start deveria aparecer");
        assert_eq!(line_start.keys, vec![Key::char('J')]);

        let whole_buffer = find("whole-buffer").expect("whole-buffer deveria aparecer");
        assert_eq!(whole_buffer.keys, vec![Key::char('a')]);

        let current_line = find("current-line").expect("current-line deveria aparecer");
        assert!(
            current_line.keys == vec![Key::char('-')],
            "the line radical, as a verb's object"
        );
        assert!(current_line.target.is_none());
    }

    #[test]
    fn catalogo_classe_sistema_ctrl_so_na_primeira_tecla() {
        let keymap = zigen_keymap();
        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());

        let save = catalog
            .iter()
            .find(|entry| entry.name == "save")
            .expect("save no catálogo");
        // Not Ctrl+Enter, which needs the Kitty protocol to arrive.
        assert_eq!(save.keys, vec![Key::char('s')]);
        assert!(save.ctrl);

        let checkpoint_new = catalog
            .iter()
            .find(|entry| entry.name == "checkpoint-new")
            .expect("checkpoint-new no catálogo");
        // The time prefix: "@" in [visual] sorts before "M-@" in
        // [universal], the same tiebreak as the split prefix.
        assert_eq!(checkpoint_new.keys, vec![Key::char('@'), Key::char('n')]);
        assert!(!checkpoint_new.ctrl);

        let history_delete = catalog
            .iter()
            .find(|entry| entry.name == "history-delete")
            .expect("history-delete no catálogo");
        assert!(history_delete.destructive);
    }

    #[test]
    fn the_catalog_shows_a_key_for_the_window_commands() {
        // docs/decisions/0015-windows.md, amendment 2026-12-12:
        // [universal] feeds the palette the same way [visual]/
        // [system] do — before this, every window command here
        // showed with no key at all (hard-coded in
        // `universal_action`, never a keymap table).
        let keymap = zigen_keymap();
        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());
        let find = |name: &str| {
            catalog
                .iter()
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{name} not in the catalog"))
        };

        let close_window = find("close-window");
        assert_eq!(
            close_window.keys,
            vec![Key::char('#'), Key::char('q'), Key::char('q')],
            "through a prefix inside a prefix"
        );
        assert!(!close_window.ctrl);

        let zoom_window = find("zoom-window");
        assert_eq!(zoom_window.keys, vec![Key::char('#'), Key::enter()]);

        let toggle_split_axis = find("toggle-split-axis");
        assert_eq!(toggle_split_axis.keys, vec![Key::char('#'), Key::char('/')]);

        let focus_left = find("focus-window-left");
        assert_eq!(focus_left.keys, vec![Key::alt_char('j')]);

        // split-right no longer has a direct Alt key (docs/decisions/
        // 0015-windows.md, split-key amendment) — it's reached
        // through the "split" prefix, "/" in [visual] (preferred over
        // "M-/" in [universal]: sorts first, same tiebreak as every
        // other duplicate-raw-entry case in `shortcut_map`).
        let split_right = find("split-right");
        assert_eq!(split_right.keys, vec![Key::char('/'), Key::char(';')]);
    }

    #[test]
    fn catalogo_e_deterministico_e_sem_nomes_duplicados() {
        let keymap = zigen_keymap();
        let catalog = english_catalog();
        let first = keymap.catalog(ModalState::Visual, &catalog);
        let second = keymap.catalog(ModalState::Visual, &catalog);
        assert_eq!(
            first, second,
            "duas chamadas deveriam devolver a mesma lista"
        );

        let mut names: Vec<&str> = first.iter().map(|entry| entry.name.as_str()).collect();
        let total = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), total, "nenhum nome deveria se repetir");

        // "move-buffer-start" é alcançável por "L" e por "g g" — a
        // dedupe deveria manter só um dos dois, não os dois.
        let occurrences = first
            .iter()
            .filter(|entry| entry.name == "move-buffer-start")
            .count();
        assert_eq!(occurrences, 1);
    }

    #[test]
    fn comando_sem_tecla_alcanca_via_target_mesmo_sem_atalho_no_keymap() {
        // "history-delete" é removido do keymap do jeito que o
        // usuário removeria uma tecla em keymap.toml — simulado aqui
        // direto no TOML, já que este teste é do próprio ae-keys, não
        // da camada de mesclagem do ae-config (ver
        // crates/ae-config/src/keymap_layer.rs pro teste de ponta a
        // ponta com "chave = false").
        let keymap = Keymap::from_toml_str(&zigen::KEYMAP.replace(
            "z = { action = \"history-delete\", destructive = true }\n",
            "",
        ))
        .expect("keymap válido sem o 'z' de history-delete");

        let entry = keymap
            .catalog(ModalState::Visual, &english_catalog())
            .into_iter()
            .find(|entry| entry.name == "history-delete")
            .expect("history-delete deveria continuar no catálogo");
        assert!(entry.keys.is_empty());
        assert!(
            !entry.destructive,
            "sem vínculo nenhum, não há de onde vir a marca destrutiva"
        );
        assert_eq!(
            entry.target,
            Some(CommandTarget::System(SystemAction::HistoryDelete)),
            "mesmo sem tecla, o alvo de execução direta continua resolvendo"
        );
    }

    #[test]
    fn the_time_prefix_holds_the_history_keys() {
        let keymap = zigen_keymap();

        // Ctrl+t is gone; "@" in [visual] and "M-@" in [universal]
        // open the same "time" prefix.
        assert_eq!(keymap.system_action(&Key::char('t')), None);
        assert_eq!(
            keymap.visual.get(&Key::char('@')),
            Some(&Binding::Prefix("time".to_string()))
        );
        assert_eq!(
            keymap.universal.get(&Key::alt_char('@')),
            Some(&Binding::Prefix("time".to_string()))
        );

        for (key, action) in [
            ('n', SystemAction::CheckpointNew),
            ('=', SystemAction::CheckpointDiff),
            ('r', SystemAction::CheckpointRestore),
            ('-', SystemAction::CheckpointBlame),
            ('h', SystemAction::ReviewOpen),
            ('a', SystemAction::GoToAgent),
            ('z', SystemAction::HistoryDelete),
        ] {
            assert_eq!(
                keymap.prefix_action("time", Key::char(key)),
                Some(Action::System(action)),
                "@ {key}"
            );
        }
        assert_eq!(keymap.prefix_action("time", Key::char('x')), None);

        assert!(keymap.is_destructive("time", Key::char('z')));
        assert!(!keymap.is_destructive("time", Key::char('n')));
    }

    #[test]
    fn a_prefix_that_opens_itself_is_an_error() {
        for source in [
            "[prefixes.a]\nx = { prefix = \"a\" }\n",
            "[prefixes.a]\nx = { prefix = \"b\" }\n[prefixes.b]\nx = { prefix = \"a\" }\n",
        ] {
            assert!(matches!(
                Keymap::from_toml_str(source),
                Err(KeymapError::PrefixLoop(_))
            ));
        }
        // The same prefix twice, with no way back to itself, is fine.
        Keymap::from_toml_str(
            "[prefixes.a]\nx = { prefix = \"b\" }\ny = { prefix = \"b\" }\n[prefixes.b]\nx = \"undo\"\n",
        )
        .expect("no loop");
    }

    #[test]
    fn a_modal_table_can_name_a_system_command() {
        assert_eq!(
            parse_modal_or_system_action("checkpoint-new").unwrap(),
            Action::System(SystemAction::CheckpointNew)
        );
        assert_eq!(
            parse_modal_or_system_action("move-left").unwrap(),
            Action::MoveLeft
        );
        assert!(matches!(
            parse_modal_or_system_action("no-such-command"),
            Err(KeymapError::UnknownAction(name)) if name == "no-such-command"
        ));
    }

    #[test]
    fn a_leftover_system_prefixes_table_is_ignored() {
        let source = format!(
            "{}\n[system_prefixes.tempo]\nn = \"checkpoint-new\"\n",
            zigen::KEYMAP
        );
        let keymap = Keymap::from_toml_str(&source).expect("an old table must not break loading");
        assert_eq!(keymap.system_action(&Key::char('t')), None);
    }

    #[test]
    fn nome_antigo_de_prompt_resolve_pro_mesmo_action_que_o_novo() {
        assert_eq!(
            parse_action("goto-line").unwrap(),
            parse_action("prompt-goto-line").unwrap()
        );
        assert_eq!(
            parse_action("search").unwrap(),
            parse_action("prompt-search").unwrap()
        );
    }

    // `zigen::KEYMAP` já termina com `[aliases]` — acrescentar
    // linhas direto no fim do fonte preenche essa mesma tabela, sem
    // reabrir a seção (TOML recusa declarar `[aliases]` duas vezes).
    fn default_toml_com_alias(alias: &str, alvo: &str) -> String {
        format!("{}\n{alias} = \"{alvo}\"\n", zigen::KEYMAP)
    }

    #[test]
    fn aliases_resolve_remove_com_false_e_recusa_alvo_inexistente() {
        let keymap = Keymap::from_toml_str(&default_toml_com_alias("w", "save")).unwrap();
        assert_eq!(keymap.resolve_alias("w"), "save");
        assert_eq!(keymap.resolve_alias("save"), "save");
        assert_eq!(keymap.resolve_alias("inexistente"), "inexistente");

        let err = Keymap::from_toml_str(&default_toml_com_alias("w", "voar")).unwrap_err();
        assert!(matches!(err, KeymapError::UnknownCommand(ref name) if name == "voar"));
    }

    #[test]
    fn alias_nao_pode_coincidir_com_nome_de_comando_existente() {
        let err = Keymap::from_toml_str(&default_toml_com_alias("search", "save")).unwrap_err();
        assert!(matches!(err, KeymapError::AliasShadowsCommand(ref name) if name == "search"));
    }

    #[test]
    fn catalog_entry_carrega_os_apelidos_do_nome_real() {
        let keymap = Keymap::from_toml_str(&default_toml_com_alias("w", "save")).unwrap();
        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());
        let save = catalog.iter().find(|entry| entry.name == "save").unwrap();
        assert_eq!(save.aliases, vec!["w".to_string()]);
        let quit = catalog.iter().find(|entry| entry.name == "quit").unwrap();
        assert!(quit.aliases.is_empty());
    }

    #[test]
    fn former_names_run_the_command_and_stay_hidden() {
        let keymap = zigen_keymap();
        for (former, now) in [
            ("open-command-palette", "list-commands"),
            ("checkpoint-list", "list-checkpoints"),
            ("message-history", "list-messages"),
            ("review-open-picker", "list-hunks"),
            ("previous-buffer", "switch-buffer"),
        ] {
            assert_eq!(keymap.resolve_alias(former), now);
            assert!(
                parse_action(former).is_err(),
                "{former} is no command any more"
            );
        }
        // switch-buffer names Alt+b's command now: the list's old name
        // is gone, not an alias.
        assert_eq!(keymap.resolve_alias("switch-buffer"), "switch-buffer");
        let catalog = keymap.catalog(ModalState::Visual, &english_catalog());
        let aliased = catalog.iter().filter(|entry| !entry.aliases.is_empty());
        let shown: Vec<_> = aliased.map(|e| (e.name.as_str(), &e.aliases)).collect();
        assert_eq!(
            shown,
            [("do-not-disturb", &vec!["dnd".to_string()])],
            "a former name is never shown, an alias is"
        );
        assert!(
            catalog
                .iter()
                .all(|entry| !entry.name.contains("previous-buffer"))
        );
    }

    #[test]
    fn a_former_name_cant_be_a_command_or_point_nowhere() {
        let with = |line: &str| {
            zigen::KEYMAP.replace("[former-names]\n", &format!("[former-names]\n{line}\n"))
        };
        let err = Keymap::from_toml_str(&with("list-buffers = \"save\"")).unwrap_err();
        assert!(
            matches!(err, KeymapError::AliasShadowsCommand(ref name) if name == "list-buffers")
        );
        let err = Keymap::from_toml_str(&with("old-save = \"fly\"")).unwrap_err();
        assert!(matches!(err, KeymapError::UnknownCommand(ref name) if name == "fly"));
    }
}
