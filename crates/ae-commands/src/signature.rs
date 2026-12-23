//! O vocabulário de tipo de argumento (docs/decisions/0013-linha-de-
//! comando.md) — separado do `args_schema` (JSON Schema via
//! `schemars`, em `registry.rs`), que já serve o MCP: aqui o que
//! importa é a UI de quem digita (completar com Tab, validar antes
//! de executar), não o formato que um agente de IA manda. Só dados,
//! sem teclas nem UI — igual ao resto do crate.
//!
//! Nenhum `CommandSpec` usa isto ainda (etapa 3a só tem o
//! `args_schema`); é a `ae::palette` (linha de comando) quem
//! declara, hoje, a assinatura dos únicos comandos que pedem
//! argumento por teclado (`goto-line`, `checkpoint-new`,
//! `checkpoint-restore`, `search`) — ver issue #52 pra quando os dois
//! catálogos (`ae-keys`/`ae-commands`) se unificarem de verdade.

use std::time::Duration;

/// O tipo de um argumento, pro bastante que uma UI de linha de
/// comando precisa saber pra completar (`Tab`) e validar antes de
/// executar — não o esquema JSON inteiro. `Path`/`Enum` ainda não têm
/// nenhum comando usando-os (nenhum completa por `Path`/`Enum` nesta
/// etapa); ficam declarados porque são parte do vocabulário pedido,
/// pra quando um comando precisar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// Um caminho de arquivo do projeto.
    Path,
    /// O nome (ou trecho do nome/id) de um checkpoint existente.
    Checkpoint,
    /// Um número inteiro não negativo (ex.: uma linha).
    Number,
    /// Texto livre, sem validação nem completar.
    FreeText,
    /// A time, like `30m` or `1h30m` ([`parse_duration`]).
    Duration,
    /// Um valor entre um conjunto fixo.
    Enum(&'static [&'static str]),
}

/// Um argumento de uma assinatura — nome (pra mostrar na echo area),
/// tipo, e se pode ficar de fora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    pub optional: bool,
}

/// `90s`, `30m`, `2h`, `1h30m`: numbers with their units, added up.
/// `None` for anything else, and for no time at all.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let mut seconds: u64 = 0;
    let mut number = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        let unit = match c.to_ascii_lowercase() {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        let part = number.parse::<u64>().ok()?.checked_mul(unit)?;
        seconds = seconds.checked_add(part)?;
        number.clear();
    }
    (number.is_empty() && seconds > 0).then(|| Duration::from_secs(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_numbers_with_units() {
        let seconds = |text| parse_duration(text).map(|time| time.as_secs());
        assert_eq!(seconds("90s"), Some(90));
        assert_eq!(seconds(" 30m "), Some(1_800));
        assert_eq!(seconds("2h"), Some(7_200));
        assert_eq!(seconds("1h30m"), Some(5_400));
        assert_eq!(seconds("1H 30M"), None);
        for bad in [
            "",
            "30",
            "m",
            "1h30",
            "-5m",
            "0m",
            "5 minutes",
            "99999999999999999999h",
        ] {
            assert_eq!(seconds(bad), None, "{bad:?}");
        }
    }
}
