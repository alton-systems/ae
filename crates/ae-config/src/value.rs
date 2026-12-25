use toml_edit::Item;

/// O valor resolvido de uma opção — genérico o bastante pra guardar
/// qualquer uma das opções da tabela única (`crate::spec::OPTIONS`),
/// antes de virar o campo tipado correspondente em [`crate::Config`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionValue {
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<String>),
}

impl OptionValue {
    /// The value `item` holds, if it is of a type an option can have.
    pub(crate) fn of(item: &Item) -> Option<OptionValue> {
        if let Some(value) = item.as_bool() {
            Some(OptionValue::Bool(value))
        } else if let Some(value) = item.as_integer() {
            Some(OptionValue::Int(value))
        } else if let Some(value) = item.as_str() {
            Some(OptionValue::Str(value.to_string()))
        } else {
            let strings = item.as_array()?.iter();
            let strings = strings.map(|value| value.as_str().map(str::to_string));
            strings.collect::<Option<_>>().map(OptionValue::List)
        }
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self {
            OptionValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn as_int(&self) -> Option<i64> {
        match self {
            OptionValue::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub(crate) fn as_list(&self) -> Option<&[String]> {
        match self {
            OptionValue::List(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            OptionValue::Str(value) => Some(value),
            _ => None,
        }
    }
}
