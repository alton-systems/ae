//! Quebra de linha visual (soft wrap) —
//! docs/decisions/0011-quebra-de-linha.md. Dois níveis:
//!
//! - [`wrap_line`]: puramente texto + largura — dada uma linha lógica
//!   (uma `&str`, sem terminador) e uma largura em colunas, devolve os
//!   [`VisualSegment`]s em que ela se divide. Não sabe de `Document`.
//! - [`forward_rows`]/[`backward_anchor`]/[`anchor_start_offset`]:
//!   sobre um [`Document`], mas nunca tocam mais que a região visível
//!   (mais um pouco) — item 2/7 do roadmap desta etapa: nunca
//!   recalculam o arquivo inteiro.
//!
//! `wrap_line` mede largura com `unicode-width` direto, nunca
//! `helix_core` — só `ae-text` pode importar essa crate (decisão
//! 0001). Por isso a fórmula de [`grapheme_width`] é uma cópia
//! deliberada de `helix_core::graphemes::grapheme_width` (ver o
//! comentário dela): as duas precisam concordar sempre, senão o
//! cursor (posicionado por `ae_text::Document`, sobre o rope de
//! verdade) poderia cair numa coluna que este módulo já decidiu que
//! pertence à próxima linha visual. `Cargo.toml` trava `unicode-width`
//! na mesma versão exata que `helix-core` usa, pelo mesmo motivo.

use ae_text::Document;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Um trecho visual de uma linha lógica — o que cabe numa linha da
/// tela quando a quebra está ligada. `start_char`/`end_char` são
/// deslocamentos em caracteres **relativos ao início da linha
/// lógica** (nunca do documento inteiro) — meio-abertos, e
/// contíguos entre segmentos consecutivos da mesma linha
/// (`segments[i].end_char == segments[i + 1].start_char`): todo
/// caractere da linha pertence a exatamente um segmento, sem lacuna.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisualSegment {
    pub start_char: usize,
    pub end_char: usize,
    /// `true` só pro primeiro segmento da linha — é quem leva o
    /// número na régua (item 3 do roadmap); os demais levam o
    /// marcador de continuação (`ae::ui`).
    pub is_first: bool,
    /// Colunas de indentação (a mesma indentação da própria linha
    /// lógica) que toda continuação reserva à esquerda, pra
    /// listas/citações de Markdown ficarem alinhadas — `0` no
    /// primeiro segmento (a indentação já é texto normal ali, não
    /// um espaço extra desenhado por fora).
    pub indent_cols: usize,
}

/// Largura visual de um grapheme — cópia deliberada de
/// `helix_core::graphemes::grapheme_width` (ver o comentário do
/// módulo pelo porquê de duplicar em vez de importar).
fn grapheme_width(g: &str) -> usize {
    if g.as_bytes()[0] <= 127 {
        1
    } else {
        g.width().max(1)
    }
}

/// `(char_inicial, char_final, largura, texto)` de cada grapheme de
/// `text`, em ordem — `char_final` é sempre `char_inicial` do próximo.
fn graphemes_of(text: &str) -> Vec<(usize, usize, usize, &str)> {
    let mut out = Vec::new();
    let mut char_idx = 0;
    for g in text.graphemes(true) {
        let len = g.chars().count();
        out.push((char_idx, char_idx + len, grapheme_width(g), g));
        char_idx += len;
    }
    out
}

/// Quantas colunas a indentação (espaços/tabs contíguos) no início de
/// `graphemes` ocupa.
fn plain_whitespace_cols(graphemes: &[(usize, usize, usize, &str)]) -> usize {
    let mut cols = 0;
    for &(.., w, text) in graphemes {
        if text == " " || text == "\t" {
            cols += w;
        } else {
            break;
        }
    }
    cols
}

/// Indentação pendurada (*hanging indent*) de um item de lista
/// (`- `/`* `/`+ `/`1. `/`1) `) ou de uma citação (`> `, podendo
/// repetir pra uma citação aninhada, e podendo conter uma lista
/// dentro — `> - item`) no início de `graphemes` — só pra buffers
/// Markdown (docs/decisions/0011-quebra-de-linha.md §1): a
/// continuação deve alinhar com o **texto** depois do marcador, não
/// com o próprio marcador, que nunca é repetido numa continuação
/// (só a largura dele conta como recuo). `None` se a linha não
/// começa com nenhum dos dois — cai na indentação normal (só
/// espaços/tabs, `plain_whitespace_cols`).
fn markdown_hanging_prefix_cols(graphemes: &[(usize, usize, usize, &str)]) -> Option<usize> {
    let mut i = 0;
    let mut cols = plain_whitespace_cols(graphemes);
    while i < graphemes.len() && matches!(graphemes[i].3, " " | "\t") {
        i += 1;
    }

    let mut saw_marker = false;

    // Zero ou mais "> " (citação, aninhada: "> > ") — cada ">" conta,
    // com ou sem o espaço depois (`>texto` também é citação).
    while i < graphemes.len() && graphemes[i].3 == ">" {
        cols += graphemes[i].2;
        i += 1;
        saw_marker = true;
        while i < graphemes.len() && graphemes[i].3 == " " {
            cols += graphemes[i].2;
            i += 1;
        }
    }

    // Marcador de lista: "-"/"*"/"+" seguido de espaço, ou um ou mais
    // dígitos seguidos de "."/")" e espaço — dentro ou fora de uma
    // citação ("> - item").
    if i < graphemes.len() {
        let is_digit =
            |s: &str| s.len() == 1 && s.chars().next().is_some_and(|c| c.is_ascii_digit());
        if is_digit(graphemes[i].3) {
            let digits_start = i;
            let mut j = i;
            while j < graphemes.len() && is_digit(graphemes[j].3) {
                j += 1;
            }
            if j < graphemes.len()
                && matches!(graphemes[j].3, "." | ")")
                && j + 1 < graphemes.len()
                && graphemes[j + 1].3 == " "
            {
                for &(.., w, _) in &graphemes[digits_start..=j + 1] {
                    cols += w;
                }
                saw_marker = true;
            }
        } else if matches!(graphemes[i].3, "-" | "*" | "+")
            && i + 1 < graphemes.len()
            && graphemes[i + 1].3 == " "
        {
            cols += graphemes[i].2 + graphemes[i + 1].2;
            saw_marker = true;
        }
    }

    saw_marker.then_some(cols)
}

/// Quantas colunas toda continuação desta linha deve reservar à
/// esquerda — indentação pendurada de Markdown (§1 da ADR, só se
/// `markdown`) se houver lista/citação, senão só a indentação normal
/// (espaços/tabs). Travada bem abaixo de `width`, pra sempre sobrar
/// pelo menos 1 coluna de conteúdo numa continuação, mesmo numa linha
/// absurdamente indentada numa tela estreita.
fn leading_indent_cols(
    graphemes: &[(usize, usize, usize, &str)],
    width: usize,
    markdown: bool,
) -> usize {
    let cols = if markdown {
        markdown_hanging_prefix_cols(graphemes).unwrap_or_else(|| plain_whitespace_cols(graphemes))
    } else {
        plain_whitespace_cols(graphemes)
    };
    cols.min(width.saturating_sub(1))
}

/// Quebra `text` (uma linha lógica, sem `\n`/`\r`) pra caber em
/// `width` colunas — limite de palavra (o espaço `' '`, ASCII); uma
/// palavra maior que `width` quebra no caractere (item 2 do
/// roadmap). `width` nunca é tratado como menor que 1. Uma linha
/// vazia devolve um único segmento vazio (`start == end == 0`);
/// nunca devolve uma lista vazia. `markdown` liga a indentação
/// pendurada de lista/citação (`leading_indent_cols`) — só vale pra
/// buffers Markdown (ADR 0011 §1); em qualquer outro, a indentação de
/// uma continuação é só a indentação (espaços/tabs) da própria linha.
pub fn wrap_line(text: &str, width: usize, markdown: bool) -> Vec<VisualSegment> {
    let width = width.max(1);
    let graphemes = graphemes_of(text);
    let indent_cols = leading_indent_cols(&graphemes, width, markdown);

    if graphemes.is_empty() {
        return vec![VisualSegment {
            start_char: 0,
            end_char: 0,
            is_first: true,
            indent_cols,
        }];
    }

    let mut segments: Vec<VisualSegment> = Vec::new();
    let mut seg_start = 0usize;
    let mut cur_width = 0usize;
    // (char de corte, largura acumulada até ali) do último espaço já
    // **incluído** no segmento atual — candidato a ponto de quebra
    // pra quando uma palavra não couber.
    let mut last_space: Option<(usize, usize)> = None;

    let mut i = 0;
    while i < graphemes.len() {
        let (g_start, g_end, g_width, g_text) = graphemes[i];
        let limit = if segments.is_empty() {
            width
        } else {
            width.saturating_sub(indent_cols).max(1)
        };

        if cur_width > 0 && cur_width + g_width > limit {
            if g_text == " " {
                // O próprio espaço que não cabe já é, ele mesmo, um
                // ponto de quebra melhor que qualquer `last_space`
                // mais antigo (usa a largura inteira disponível) —
                // descartado, a próxima linha nunca começa com ele.
                segments.push(VisualSegment {
                    start_char: seg_start,
                    end_char: g_start,
                    is_first: segments.is_empty(),
                    indent_cols,
                });
                seg_start = g_end;
                cur_width = 0;
                last_space = None;
                i += 1;
                continue;
            }
            match last_space.take() {
                Some((cut, cut_width)) => {
                    segments.push(VisualSegment {
                        start_char: seg_start,
                        end_char: cut,
                        is_first: segments.is_empty(),
                        indent_cols,
                    });
                    seg_start = cut;
                    cur_width -= cut_width;
                }
                None => {
                    segments.push(VisualSegment {
                        start_char: seg_start,
                        end_char: g_start,
                        is_first: segments.is_empty(),
                        indent_cols,
                    });
                    seg_start = g_start;
                    cur_width = 0;
                }
            }
            // Reavalia o mesmo grapheme contra o limite da nova linha
            // (menor numa continuação, por causa da indentação) —
            // nunca avança `i` aqui.
            continue;
        }

        cur_width += g_width;
        if g_text == " " {
            last_space = Some((g_end, cur_width));
        }
        i += 1;
    }

    segments.push(VisualSegment {
        start_char: seg_start,
        end_char: graphemes.last().expect("graphemes não está vazio aqui").1,
        is_first: segments.is_empty(),
        indent_cols,
    });
    segments
}

/// Um segmento cobrindo a linha lógica inteira — o que `wrap_line`
/// devolveria sem nenhuma quebra; usado quando a quebra está
/// desligada, pra `forward_rows` ter um único código pros dois casos.
fn whole_line_segment(len_chars: usize) -> VisualSegment {
    VisualSegment {
        start_char: 0,
        end_char: len_chars,
        is_first: true,
        indent_cols: 0,
    }
}

/// Se `path` é um arquivo Markdown (`.md`/`.markdown`) — só esses
/// buffers ganham a indentação pendurada de lista/citação
/// (`markdown_hanging_prefix_cols`, ADR 0011 §1). `App::effective_wrap`
/// usa a mesma extensão pra decidir `wrap = "auto"`, mas esse também
/// liga em `.txt`, que não ganha indentação pendurada — os dois
/// nunca podem ser a mesma checagem.
pub fn is_markdown(path: Option<&std::path::Path>) -> bool {
    matches!(
        path.and_then(|p| p.extension()).and_then(|e| e.to_str()),
        Some("md") | Some("markdown")
    )
}

/// Os segmentos visuais da linha lógica `line` — `wrap_line` de
/// verdade se `wrap`, ou [`whole_line_segment`] (um segmento só, a
/// linha inteira) se não. Único lugar que decide entre os dois, e
/// entre indentação pendurada ou não (`is_markdown`, a partir do
/// caminho do próprio documento) — usado por toda função deste
/// módulo que precisa de "os segmentos de uma linha", nunca duplicado.
pub fn segments_for_line(
    document: &Document,
    wrap: bool,
    width: usize,
    line: usize,
) -> Vec<VisualSegment> {
    #[cfg(test)]
    LINES_LAID_OUT.with(|count| count.set(count.get() + 1));
    if wrap {
        wrap_line(&document.line(line), width, is_markdown(document.path()))
    } else {
        vec![whole_line_segment(document.line(line).chars().count())]
    }
}

#[cfg(test)]
thread_local! {
    /// How many document lines `segments_for_line` laid out on this
    /// thread: work a test can count, where timing it would depend on
    /// how busy the machine is.
    static LINES_LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The count `segments_for_line` keeps on this thread, which this
/// resets.
#[cfg(test)]
pub(crate) fn take_lines_laid_out() -> usize {
    LINES_LAID_OUT.with(|count| count.replace(0))
}

/// Em que índice de `segments` o deslocamento `local_char`
/// (relativo ao início da linha) cai — o último, se `local_char` for
/// o fim da linha (cursor depois do último caractere, posição
/// válida). `segments` nunca está vazio (ver `wrap_line`).
///
/// Um espaço descartado na quebra (`wrap_line`, o que não cabe e não
/// pertence a nenhum segmento — fica numa lacuna entre o fim de um e
/// o início do próximo) cai, por esta busca, no segmento **seguinte**
/// (`local_char < s.end_char` já é verdade pra ele, mesmo que
/// `local_char` seja menor que `s.start_char` também) — decisão
/// deliberada, documentada na ADR 0011 §2: o cursor sentado nesse
/// espaço aparece no início da próxima linha visual, nunca além do
/// fim da anterior. `Document::visual_width_between` cobre o resto:
/// chamada com `from` (início do segmento seguinte) maior que `to`
/// (a posição real, mais atrás), devolve `0` em vez de um resultado
/// sem sentido — é o que posiciona o cursor bem no início dele.
pub fn segment_index_for_char(segments: &[VisualSegment], local_char: usize) -> usize {
    segments
        .iter()
        .position(|s| local_char < s.end_char)
        .unwrap_or(segments.len() - 1)
}

/// Âncora de rolagem: a linha lógica que começa a tela, mais quantos
/// segmentos visuais dela já "rolaram" pra fora — sempre `0` sem
/// quebra (ver docs/decisions/0011-quebra-de-linha.md §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollAnchor {
    pub line: usize,
    pub sub: usize,
}

/// Uma linha visual pronta pra desenhar/posicionar o cursor — a linha
/// lógica de onde veio, mais o trecho dela.
#[derive(Debug, Clone, Copy)]
pub struct VisualRow {
    pub logical_line: usize,
    pub segment: VisualSegment,
}

/// As `rows` linhas visuais a partir de `anchor` (pulando os
/// primeiros `anchor.sub` segmentos da própria `anchor.line`) — nunca
/// olha pra nenhuma linha lógica alem do necessário pra cobrir `rows`
/// linhas visuais (item 7 do roadmap: só a região visível). Devolve
/// menos que `rows` se o documento acabar antes.
pub fn forward_rows(
    document: &Document,
    wrap: bool,
    width: usize,
    anchor: ScrollAnchor,
    rows: usize,
) -> Vec<VisualRow> {
    let mut out = Vec::with_capacity(rows);
    let total_lines = document.len_lines();
    if total_lines == 0 || rows == 0 {
        return out;
    }

    let mut line = anchor.line.min(total_lines - 1);
    let mut skip = anchor.sub;
    while line < total_lines && out.len() < rows {
        let segments = segments_for_line(document, wrap, width, line);
        for segment in segments.into_iter().skip(skip) {
            out.push(VisualRow {
                logical_line: line,
                segment,
            });
            if out.len() == rows {
                break;
            }
        }
        skip = 0;
        line += 1;
    }
    out
}

/// A âncora que deixa exatamente `rows` linhas visuais terminando em
/// `(end_line, end_sub)` (inclusive) — usada pra rolar a tela de
/// forma que o cursor fique na última linha visível, sem nunca
/// percorrer mais que `rows` linhas lógicas pra trás (item 7).
pub fn backward_anchor(
    document: &Document,
    wrap: bool,
    width: usize,
    end_line: usize,
    end_sub: usize,
    rows: usize,
) -> ScrollAnchor {
    if rows == 0 {
        return ScrollAnchor {
            line: end_line,
            sub: end_sub,
        };
    }

    let mut needed = rows;
    let mut line = end_line;
    let mut available = end_sub + 1;
    loop {
        if available >= needed {
            return ScrollAnchor {
                line,
                sub: available - needed,
            };
        }
        needed -= available;
        if line == 0 {
            return ScrollAnchor { line: 0, sub: 0 };
        }
        line -= 1;
        available = segments_for_line(document, wrap, width, line).len();
    }
}

/// O deslocamento global (em caracteres do documento) de onde
/// `anchor` começa, sob a largura atual — sempre recalculado do zero
/// (barato: no máximo uma linha, a própria `anchor.line`), pra nunca
/// confiar num `sub` calculado sob uma largura antiga (ex.: antes do
/// terminal ser redimensionado).
pub fn anchor_start_offset(
    document: &Document,
    wrap: bool,
    width: usize,
    anchor: ScrollAnchor,
) -> usize {
    let line_start = document.line_start_offset(anchor.line);
    if !wrap || anchor.sub == 0 {
        return line_start;
    }
    let segments = segments_for_line(document, wrap, width, anchor.line);
    let idx = anchor.sub.min(segments.len() - 1);
    line_start + segments[idx].start_char
}

/// A coluna "de tela" de `local_visual` (colunas dentro do próprio
/// segmento, sem contar a indentação) — soma a indentação de volta
/// pra uma continuação, pra mover o cursor verticalmente preservar a
/// coluna onde ele aparece na tela, não a coluna dentro do texto real
/// do segmento (`ae::app`, movimento por linha visual, item 4).
pub fn screen_column(segment: &VisualSegment, local_visual: usize) -> usize {
    if segment.is_first {
        local_visual
    } else {
        segment.indent_cols + local_visual
    }
}

/// O inverso de [`screen_column`]: a coluna local (dentro do texto do
/// segmento) que corresponde à coluna de tela `screen_col`.
pub fn local_column(segment: &VisualSegment, screen_col: usize) -> usize {
    if segment.is_first {
        screen_col
    } else {
        screen_col.saturating_sub(segment.indent_cols)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(segments: &[VisualSegment], line: &str) -> Vec<String> {
        segments
            .iter()
            .map(|s| {
                line.chars()
                    .skip(s.start_char)
                    .take(s.end_char - s.start_char)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn linha_vazia_e_um_segmento_so_vazio() {
        let segments = wrap_line("", 10, false);
        assert_eq!(segments.len(), 1);
        assert_eq!(
            segments[0],
            VisualSegment {
                start_char: 0,
                end_char: 0,
                is_first: true,
                indent_cols: 0,
            }
        );
    }

    #[test]
    fn linha_que_cabe_inteira_e_um_segmento_so() {
        let segments = wrap_line("ola mundo", 20, false);
        assert_eq!(segments.len(), 1);
        assert_eq!(texts(&segments, "ola mundo"), vec!["ola mundo"]);
    }

    #[test]
    fn linha_que_termina_exatamente_na_largura_nao_quebra() {
        // "ola mundo" tem 9 caracteres.
        let segments = wrap_line("ola mundo", 9, false);
        assert_eq!(segments.len(), 1);
    }

    #[test]
    fn quebra_no_espaco_mais_proximo_do_limite() {
        let line = "ola mundo cruel";
        let segments = wrap_line(line, 9, false);
        assert_eq!(texts(&segments, line), vec!["ola mundo", "cruel"]);
        assert!(segments[0].is_first);
        assert!(!segments[1].is_first);
    }

    #[test]
    fn palavra_maior_que_a_largura_quebra_no_caractere() {
        let line = "abcdefghijklmnop";
        let segments = wrap_line(line, 5, false);
        assert_eq!(texts(&segments, line), vec!["abcde", "fghij", "klmno", "p"]);
    }

    #[test]
    fn indentacao_se_repete_nas_continuacoes_e_reduz_a_largura_disponivel() {
        // Sem markdown (`false`): só os 4 espaços de indentação
        // contam, o "- " não é reconhecido como marcador — largura
        // 10, a continuação tem 6 colunas de conteúdo.
        let line = "    - item muito longo que quebra";
        let segments = wrap_line(line, 10, false);
        assert!(segments.len() > 1);
        for s in &segments {
            assert_eq!(s.indent_cols, 4);
        }
        assert!(segments[0].is_first);
        for s in &segments[1..] {
            assert!(!s.is_first);
        }
    }

    /// Indentação pendurada de Markdown (ADR 0011 §1): a largura do
    /// prefixo reconhecido em `line` deveria ser `indent_cols` em
    /// toda continuação — nunca o marcador repetido, só a largura
    /// dele como recuo.
    fn assert_hanging_indent(
        line: &str,
        width: usize,
        expected_indent: usize,
    ) -> Vec<VisualSegment> {
        let segments = wrap_line(line, width, true);
        assert!(
            segments.len() > 1,
            "a linha deveria quebrar em mais de um segmento: {line:?}"
        );
        for s in &segments {
            assert_eq!(
                s.indent_cols, expected_indent,
                "indent_cols errado pra {line:?}: {s:?}"
            );
        }
        segments
    }

    #[test]
    fn markdown_lista_com_marcador_de_asterisco_ou_traco() {
        for marker in ["- ", "* ", "+ "] {
            let line = format!("{marker}item de lista bem longo que precisa quebrar a linha");
            // Largura do marcador ("- ", "* ", "+ ") é sempre 2.
            assert_hanging_indent(&line, 15, 2);
        }
    }

    #[test]
    fn markdown_lista_numerada() {
        for marker in ["1. ", "9) ", "12. "] {
            let line = format!("{marker}item de lista numerada bem longo que precisa quebrar");
            assert_hanging_indent(&line, 15, marker.chars().count());
        }
    }

    #[test]
    fn markdown_citacao() {
        let line = "> uma citação bem longa que precisa quebrar em mais de uma linha";
        // "> " tem largura 2.
        assert_hanging_indent(line, 15, 2);
    }

    #[test]
    fn markdown_citacao_aninhada() {
        let line = "> > uma citação aninhada bem longa que precisa quebrar a linha";
        // "> > " tem largura 4.
        assert_hanging_indent(line, 15, 4);
    }

    #[test]
    fn markdown_lista_dentro_de_citacao() {
        let line = "> - um item de lista dentro de uma citação, bem longo";
        // "> - " tem largura 4.
        assert_hanging_indent(line, 15, 4);
    }

    #[test]
    fn markdown_sem_lista_nem_citacao_usa_so_a_indentacao_normal() {
        // Um parágrafo comum, só com indentação de espaços — a
        // detecção de marcador não encontra nada, cai no mesmo
        // comportamento de antes (só a largura dos espaços).
        let line = "  texto comum, indentado, bem longo pra precisar quebrar a linha";
        assert_hanging_indent(line, 15, 2);
    }

    #[test]
    fn markdown_trava_a_indentacao_bem_abaixo_da_largura() {
        // Marcador mais largo que a tela — ainda sobra pelo menos 1
        // coluna de conteúdo na continuação (mesma trava de antes).
        let segments = wrap_line(
            "1234567890. item bem longo que quebra a linha toda",
            5,
            true,
        );
        assert!(segments.len() > 1);
        for s in &segments {
            assert!(
                s.indent_cols < 5,
                "indent_cols {} >= largura 5",
                s.indent_cols
            );
        }
    }

    #[test]
    fn caractere_largo_cjk_conta_duas_colunas() {
        let line = "a猫b猫c"; // 猫 = largura 2
        let segments = wrap_line(line, 3, false);
        // a(1) 猫(2) = 3 -> cabe; mais nada cabe (b seria 4).
        assert_eq!(texts(&segments, line), vec!["a猫", "b猫", "c"]);
    }

    #[test]
    fn segment_index_for_char_acha_o_segmento_certo_inclusive_no_fim() {
        let segments = wrap_line("abcdefghijklmnop", 5, false);
        assert_eq!(segment_index_for_char(&segments, 0), 0);
        assert_eq!(segment_index_for_char(&segments, 4), 0);
        assert_eq!(segment_index_for_char(&segments, 5), 1);
        assert_eq!(segment_index_for_char(&segments, 16), 3); // fim da linha
    }

    #[test]
    fn forward_e_backward_anchor_sao_consistentes() {
        let mut document = Document::empty();
        let mut cursor = ae_text::Cursor::at_start();
        for ch in "primeira linha bem longa que quebra\nsegunda\nterceira".chars() {
            document.insert_char(&mut cursor, ch);
        }
        let width = 10;
        let rows = forward_rows(&document, true, width, ScrollAnchor::default(), 4);
        assert!(rows.len() >= 2);
        let last = *rows.last().unwrap();
        let anchor = backward_anchor(
            &document,
            true,
            width,
            last.logical_line,
            segment_index_for_char(
                &wrap_line(&document.line(last.logical_line), width, false),
                last.segment.start_char,
            ),
            rows.len(),
        );
        let rebuilt = forward_rows(&document, true, width, anchor, rows.len());
        assert_eq!(rebuilt.len(), rows.len());
        assert_eq!(rebuilt.last().unwrap().logical_line, last.logical_line);
        assert_eq!(
            rebuilt.last().unwrap().segment.start_char,
            last.segment.start_char
        );
    }
}
