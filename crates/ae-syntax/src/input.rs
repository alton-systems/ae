//! `tree_house_bindings::Input` sobre um `&str` contíguo — compartilhado
//! entre `rust::list_symbols` e `highlight` (destaque de sintaxe); ver o
//! comentário original em `rust.rs` sobre por que este é o caso mais
//! simples possível do trait (um só "chunk", sem fronteira nenhuma pra
//! caminhar).

use std::ops::Range;

use tree_house_bindings::Input;

pub(crate) struct StrInput<'a> {
    pub text: &'a str,
}

impl<'a> Input for StrInput<'a> {
    type Cursor = &'a str;

    fn cursor_at(&mut self, _offset: u32) -> &mut &'a str {
        &mut self.text
    }

    fn eq(&mut self, range1: Range<u32>, range2: Range<u32>) -> bool {
        let bytes = self.text.as_bytes();
        bytes[range1.start as usize..range1.end as usize]
            == bytes[range2.start as usize..range2.end as usize]
    }
}
