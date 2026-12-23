//! O seletor de arquivos (`Ctrl+o`, docs/keys.md §5.7) — sobreposição de
//! busca sobre os arquivos do projeto, mesma interação de
//! [`crate::palette::Palette`] (mover a seleção, `Enter`, `Esc`), mas
//! sobre caminhos em vez de comandos. A diferença que exige um módulo
//! próprio: a lista não existe de antemão (como o catálogo de
//! comandos) — vem de uma varredura do disco, que pode levar um tempo
//! perceptível num repositório grande. Essa varredura roda numa
//! thread separada (`ignore::WalkBuilder`, a mesma crate do ripgrep,
//! que já respeita `.gitignore`) e entrega os caminhos encontrados aos
//! poucos, por um canal — `FileSelector::poll_scan` absorve o que
//! chegou sem bloquear, pra quem desenha a tela nunca travar.
//!
//! Busca aproximada com a crate `nucleo`, como a paleta — mesma
//! configuração (`CaseMatching::Ignore` + `Normalization::Smart`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use ae_history::clock;
use ignore::WalkBuilder;
use nucleo::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};

/// Quantos caminhos a thread de varredura acumula antes de mandar um
/// lote pelo canal — junto com `SCAN_FLUSH_INTERVAL`, limita quantas
/// vezes `FileSelector` reclassifica a lista por segundo num
/// repositório grande, sem represar os resultados por tempo demais
/// num repositório pequeno.
const SCAN_BATCH_SIZE: usize = 500;
const SCAN_FLUSH_INTERVAL: Duration = Duration::from_millis(100);

pub struct FileSelector {
    pub query: String,
    pub selected: usize,
    /// Todo caminho já conhecido — primeiro os buffers abertos e os
    /// arquivos recentes (passados a `new`), depois o que a varredura
    /// for achando, na ordem de chegada (a varredura mesma já entrega
    /// em ordem alfabética por diretório — `sort_by_file_name` em
    /// `spawn_scan`). Relativo à raiz (`root`), a menos que um caminho
    /// inicial esteja fora dela (um buffer aberto de outro lugar) —
    /// `selected_path` resolve os dois casos.
    display: Vec<PathBuf>,
    /// Pra não duplicar um caminho que já estava nos iniciais e que a
    /// varredura também encontrou.
    seen: HashSet<PathBuf>,
    matcher: Matcher,
    /// Índices em `display`, na ordem de exibição atual.
    visible: Vec<usize>,
    /// `None` quando a varredura terminou (ou nunca existiu — testes
    /// que não chamam `new`, se algum dia houver).
    receiver: Option<Receiver<Vec<PathBuf>>>,
    root: PathBuf,
}

impl FileSelector {
    /// `root` é a raiz do projeto (ou o diretório atual, fora de um
    /// projeto — `App::selector_root`). `initial` é a ordem inicial da
    /// busca vazia (buffers abertos, depois recentes) — já formatada
    /// como `App` decide (relativo à raiz quando possível).
    pub fn new(root: PathBuf, initial: Vec<PathBuf>) -> Self {
        let mut seen = HashSet::new();
        let mut display = Vec::new();
        for path in initial {
            if seen.insert(path.clone()) {
                display.push(path);
            }
        }
        let mut selector = FileSelector {
            query: String::new(),
            selected: 0,
            display,
            seen,
            matcher: Matcher::new(Config::DEFAULT),
            visible: Vec::new(),
            receiver: Some(spawn_scan(root.clone())),
            root,
        };
        selector.rerank();
        selector
    }

    /// Digitar um caractere só pode *reduzir* quem já batia — na busca
    /// por subsequência pura do `nucleo` (`Pattern::new`, sem nenhum
    /// caractere que mude como o padrão é interpretado: espaço separa
    /// em mais de um termo exigido, e `\` escapa um espaço, virando
    /// parte literal do termo anterior em vez de separá-lo). Sem nada
    /// disso, reclassificar só precisa repontuar quem já estava
    /// visível, não `display` inteiro — a diferença entre um
    /// repositório de 50 mil arquivos continuar respondendo tecla a
    /// tecla ou não.
    ///
    /// `Pattern::new` (ao contrário de `Pattern::parse`) não dá
    /// nenhum sentido especial a `!`/`^`/`$`/`'` — são literais, só
    /// mais caractere pra bater por subsequência, e aí a suposição
    /// continua valendo. `\` é diferente: sozinha, uma `\` entra no
    /// termo como caractere literal (passa a exigir uma "\" de
    /// verdade no arquivo); mas a mesma `\` seguida de um espaço é
    /// **reinterpretada** — o par `\ ` vira um espaço literal, não
    /// mais "precisa de uma barra invertida" (`Atom::new_inner`,
    /// `split_once("\\ ")`). Então o conjunto que bate em `"a\\"` e o
    /// conjunto que bate em `"a\\ "` não têm relação de subconjunto
    /// nenhuma — só repontuar quem já batia em `"a\\"` perderia quem
    /// bate em `"a\\ "` mas não tinha uma barra invertida (revisão do
    /// PR "seletor-de-arquivos": achado com `"a\\"` -> `"a\\ "`, ver
    /// o teste `narrowing_nao_perde_match_quando_barra_invertida_
    /// escapa_o_espaco_seguinte`). Qualquer um dos seis caracteres de
    /// `has_nucleo_syntax` cai pro rerank completo — mais conservador
    /// que o estritamente necessário (só `\` importa de verdade aqui),
    /// mas simples e também correto se o código um dia trocar pra
    /// `Pattern::parse`, onde os outros quatro passam a importar.
    /// Checado antes *e* depois da tecla — apagar a `\` de um termo
    /// também pode alargar o que vinha de antes (`backspace` já
    /// sempre faz rerank completo, mas documentado aqui porque é a
    /// mesma suposição).
    pub fn push_char(&mut self, c: char) {
        let arrived = self.absorb_pending();
        let had_special_syntax = has_nucleo_syntax(&self.query);
        self.query.push(c);
        if arrived || had_special_syntax || has_nucleo_syntax(&self.query) {
            self.rerank();
        } else {
            self.rerank_narrowing();
        }
    }

    /// The same, for a paste: the files are matched once, however long it
    /// is.
    pub fn push_str(&mut self, text: &str) {
        self.absorb_pending();
        self.query.push_str(text);
        self.rerank();
    }

    pub fn backspace(&mut self) {
        self.absorb_pending();
        self.query.pop();
        self.rerank();
    }

    /// Move a seleção por `delta` posições, dando a volta nas duas
    /// pontas — mesma regra da paleta (`Palette::move_selection`).
    pub fn move_selection(&mut self, delta: isize) {
        if self.absorb_pending() {
            self.rerank();
        }
        let len = self.visible.len() as isize;
        if len == 0 {
            return;
        }
        let next = (self.selected as isize + delta).rem_euclid(len);
        self.selected = next as usize;
    }

    /// Chamado pelo loop principal a cada volta enquanto a varredura
    /// ainda está rodando (`is_scanning`), pra que os resultados
    /// apareçam na tela mesmo sem o usuário apertar nenhuma tecla —
    /// "os resultados entram aos poucos".
    pub fn poll_scan(&mut self) {
        if self.absorb_pending() {
            self.rerank();
        }
    }

    /// Every path known so far, matching or not.
    pub fn total(&self) -> usize {
        self.display.len()
    }

    pub fn is_scanning(&self) -> bool {
        self.receiver.is_some()
    }

    /// O caminho absoluto do item selecionado agora, resolvido contra
    /// `root` quando `display` guarda um caminho relativo (o caso
    /// comum — um achado da varredura, ou um recente/aberto que estava
    /// dentro da raiz). `None` com a lista de visíveis vazia.
    pub fn selected_path(&self) -> Option<PathBuf> {
        let &idx = self.visible.get(self.selected)?;
        Some(self.resolve(&self.display[idx]))
    }

    /// As entradas visíveis agora, já na ordem de exibição, pra
    /// `ui::draw_file_selector` desenhar a lista — caminhos de
    /// exibição (relativos quando possível), não os resolvidos.
    pub fn visible_entries(&self) -> impl Iterator<Item = &Path> {
        self.visible
            .iter()
            .map(move |&idx| self.display[idx].as_path())
    }

    fn resolve(&self, display: &Path) -> PathBuf {
        if display.is_absolute() {
            display.to_path_buf()
        } else {
            self.root.join(display)
        }
    }

    /// O caminho de exibição do item selecionado agora (antes de uma
    /// reclassificação) — usado por `rerank` pra tentar manter a
    /// seleção no mesmo arquivo depois que a lista mudar, em vez de
    /// voltar pro topo a cada lote novo da varredura (o que tornaria a
    /// lista impossível de navegar enquanto ela ainda está crescendo).
    fn selected_display(&self) -> Option<PathBuf> {
        let &idx = self.visible.get(self.selected)?;
        Some(self.display[idx].clone())
    }

    fn rerank(&mut self) {
        let candidates: Vec<usize> = (0..self.display.len()).collect();
        self.rerank_over(&candidates);
    }

    /// Como `rerank`, mas só repontua `self.visible` de antes — ver o
    /// comentário de `push_char` sobre por que isso é seguro.
    fn rerank_narrowing(&mut self) {
        let candidates = self.visible.clone();
        self.rerank_over(&candidates);
    }

    fn rerank_over(&mut self, candidates: &[usize]) {
        let previous = self.selected_display();
        self.visible = rank(&self.display, candidates, &self.query, &mut self.matcher);
        self.selected = previous
            .and_then(|path| {
                self.visible
                    .iter()
                    .position(|&idx| self.display[idx] == path)
            })
            .unwrap_or(0);
    }

    /// Drena o canal sem bloquear, absorvendo todo lote já pronto em
    /// `display` (sem duplicar um caminho já conhecido). Devolve se
    /// algo novo chegou — quem chama só reclassifica nesse caso.
    fn absorb_pending(&mut self) -> bool {
        let Some(receiver) = &self.receiver else {
            return false;
        };
        let mut changed = false;
        loop {
            match receiver.try_recv() {
                Ok(batch) => {
                    changed = true;
                    for path in batch {
                        if self.seen.insert(path.clone()) {
                            self.display.push(path);
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.receiver = None;
                    break;
                }
            }
        }
        changed
    }
}

/// Se `query` tem algum caractere que pode mudar como `rank` (via
/// `Pattern::new`) interpreta o padrão, não só adicionar mais um
/// caractere literal pra bater por subsequência — ver o comentário de
/// `push_char` pra qual desses de fato importa hoje (`\`, por escapar
/// um espaço seguinte) e por que os outros entram mesmo assim
/// (defesa, caso o código passe a usar `Pattern::parse`).
fn has_nucleo_syntax(query: &str) -> bool {
    query.contains([' ', '!', '^', '$', '\'', '\\'])
}

#[cfg(test)]
thread_local! {
    /// How many candidates `rank` scored on this thread: work a test
    /// can count, where timing it would depend on how busy the machine
    /// is.
    static CANDIDATES_SCORED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A ordem de exibição: busca vazia mostra `display` na própria ordem
/// (iniciais primeiro, por construção — ver `FileSelector::new`);
/// busca não vazia pontua pelo nome do arquivo e pelo caminho inteiro
/// separadamente e soma os dois com o nome pesando o dobro — assim um
/// caminho cujo arquivo bate bem fica sempre acima de um cujo match só
/// está num componente do diretório, mesmo que o segundo também bata.
fn rank(
    display: &[PathBuf],
    candidates: &[usize],
    query: &str,
    matcher: &mut Matcher,
) -> Vec<usize> {
    if query.is_empty() {
        return candidates.to_vec();
    }

    let pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut name_buf = Vec::new();
    let mut path_buf = Vec::new();
    #[cfg(test)]
    CANDIDATES_SCORED.with(|count| count.set(count.get() + candidates.len()));
    let mut scored: Vec<(usize, u32)> = Vec::new();
    for &idx in candidates {
        let path = &display[idx];
        let path_str = path.to_string_lossy();
        let name_str = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        let name_score = pattern.score(Utf32Str::new(&name_str, &mut name_buf), matcher);
        let path_score = pattern.score(Utf32Str::new(&path_str, &mut path_buf), matcher);
        let combined = match (name_score, path_score) {
            (Some(name), Some(path)) => Some(name.saturating_mul(2).saturating_add(path)),
            (Some(name), None) => Some(name.saturating_mul(2)),
            (None, Some(path)) => Some(path),
            (None, None) => None,
        };
        if let Some(score) = combined {
            scored.push((idx, score));
        }
    }
    scored.sort_by(|&(a, score_a), &(b, score_b)| {
        score_b
            .cmp(&score_a)
            .then_with(|| display[a].cmp(&display[b]))
    });
    scored.into_iter().map(|(idx, _)| idx).collect()
}

/// Varre `root` numa thread separada, mandando os arquivos achados
/// (caminhos relativos a `root`) em lotes, pelo canal devolvido —
/// respeita `.gitignore` (`ignore::WalkBuilder`, a mesma crate do
/// ripgrep) e ignora `.git/` e `target/` mesmo sem um `.gitignore` que
/// os liste (o primeiro já cai no filtro padrão de arquivo/pasta
/// oculto; o segundo não, daí o filtro explícito).
fn spawn_scan(root: PathBuf) -> Receiver<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut batch = Vec::new();
        let mut last_flush = clock::now();
        let walker = WalkBuilder::new(&root)
            .filter_entry(|entry| !matches!(entry.file_name().to_str(), Some(".git" | "target")))
            .sort_by_file_name(|a, b| a.cmp(b))
            // Sem isto, um `.gitignore` só vale dentro de um repositório
            // git de verdade (`.git/` presente) — o padrão do `ignore`,
            // pensado pro ripgrep. O seletor de arquivos também roda
            // fora de um projeto git (`App::selector_root`, "fora de um
            // projeto, lista a pasta atual"), onde um `.gitignore` sem
            // `.git` por perto ainda deveria valer.
            .require_git(false)
            .build();
        for result in walker {
            let Ok(entry) = result else { continue };
            if entry.depth() == 0 {
                continue; // a própria raiz, sempre a primeira entrada
            }
            if !entry
                .file_type()
                .is_some_and(|file_type| file_type.is_file())
            {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&root) else {
                continue;
            };
            batch.push(relative.to_path_buf());
            if batch.len() >= SCAN_BATCH_SIZE
                || clock::now().duration_since(last_flush) >= SCAN_FLUSH_INTERVAL
            {
                if tx.send(std::mem::take(&mut batch)).is_err() {
                    return; // ninguém mais está ouvindo — seletor fechado
                }
                last_flush = clock::now();
            }
        }
        if !batch.is_empty() {
            let _ = tx.send(batch);
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Espera a varredura terminar, absorvendo os lotes que forem
    /// chegando — usado pelos testes que precisam da lista completa
    /// antes de verificar alguma coisa (ranking, filtro). `deadline`
    /// evita um teste pendurado pra sempre se algo quebrar a thread de
    /// varredura.
    fn wait_for_scan(selector: &mut FileSelector) {
        let deadline = clock::now() + Duration::from_secs(10);
        while selector.is_scanning() {
            selector.poll_scan();
            assert!(clock::now() < deadline, "varredura não terminou a tempo");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn names(selector: &FileSelector) -> Vec<String> {
        selector
            .visible_entries()
            .map(|path| path.display().to_string())
            .collect()
    }

    #[test]
    fn busca_vazia_mostra_os_iniciais_primeiro_depois_o_resto() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("b.txt"), "").unwrap();
        fs::write(dir.path().join("a.txt"), "").unwrap();

        let mut selector =
            FileSelector::new(dir.path().to_path_buf(), vec![PathBuf::from("b.txt")]);
        wait_for_scan(&mut selector);

        assert_eq!(names(&selector), vec!["b.txt", "a.txt"]);
    }

    #[test]
    fn busca_por_nome_pesa_mais_que_por_caminho() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("widget.rs"), "").unwrap();
        fs::create_dir(dir.path().join("widget")).unwrap();
        fs::write(dir.path().join("widget").join("readme.md"), "").unwrap();

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);
        for c in "widget".chars() {
            selector.push_char(c);
        }

        let found = names(&selector);
        assert_eq!(
            found.first().map(String::as_str),
            Some("widget.rs"),
            "o nome do arquivo bateu direto — devia vir antes de um match só no caminho: {found:?}"
        );
    }

    /// Reprodução concreta do que `has_nucleo_syntax` existe pra
    /// evitar: nosso `rank` usa `Pattern::new` (não `Pattern::parse`),
    /// então `!`/`^`/`$`/`'` são literais — o `nucleo` não nega nem
    /// ancora nada com eles aqui. Mas `Pattern::new` ainda escapa um
    /// espaço com `\` (`Atom::new_inner`, "whitespaces can be escaped
    /// with `\`"), e é aí que a suposição de `push_char` quebra: uma
    /// `\` sozinha entra no padrão como caractere literal (precisa de
    /// uma `\` de verdade no arquivo), mas a mesma `\` seguida de um
    /// espaço muda de ideia *retroativamente* — o par `\ ` é
    /// reinterpretado como um espaço literal, não mais como "precisa
    /// de uma barra invertida". Resultado: `"a\\"` só bate em
    /// `a\x.txt` (tem a barra); `"a\\ "` só bate em `a x.txt` (tem o
    /// espaço) — dois conjuntos sem relação de subconjunto nenhuma, só
    /// repontuar quem já batia em `"a\\"` nunca acharia `a x.txt`.
    #[test]
    fn narrowing_nao_perde_match_quando_barra_invertida_escapa_o_espaco_seguinte() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "").unwrap();
        fs::write(dir.path().join("a\\x.txt"), "").unwrap(); // barra invertida literal
        fs::write(dir.path().join("a x.txt"), "").unwrap(); // espaço literal
        fs::write(dir.path().join("zzz.txt"), "").unwrap(); // nem tem "a"

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);

        selector.push_char('a');
        selector.push_char('\\'); // agora exige uma "\" literal depois do "a"
        assert_eq!(names(&selector), vec!["a\\x.txt"]);

        selector.push_char(' '); // a "\" escapa este espaço: o padrão final pede um espaço literal, não mais a barra
        assert_eq!(
            names(&selector),
            vec!["a x.txt"],
            "\"a\\ \" devia bater em quem tem um espaço depois do \"a\" — não em quem batia em \"a\\\" antes"
        );
    }

    /// Mesma garantia acima, mas tecla a tecla contra um `rank`
    /// completo de verdade (não só um caso escolhido a dedo) — pega
    /// qualquer outra consulta que algum dia reintroduza uma
    /// suposição errada sobre o que `push_char` pode estreitar com
    /// segurança, mesmo sem um exemplo concreto de arquivos pra ela.
    #[test]
    fn narrowing_bate_com_rerank_completo_tecla_a_tecla() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "a.txt",
            "ab.txt",
            "a\\x.txt",
            "a x.txt",
            "b.txt",
            "ba.txt",
            "bz.txt",
            "xyz.txt",
            "foo.txt",
            "foobar.txt",
            "readme.md",
        ] {
            fs::write(dir.path().join(name), "").unwrap();
        }

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);
        let all_candidates: Vec<usize> = (0..selector.display.len()).collect();

        for query in [
            "a !", "a !b", "!b", "!ba", "foo", "foo$", "a b", "a\\ b", "a\\ ",
        ] {
            while !selector.query.is_empty() {
                selector.backspace();
            }
            for c in query.chars() {
                selector.push_char(c);
                let mut ground_truth_matcher = Matcher::new(Config::DEFAULT);
                let expected = rank(
                    &selector.display,
                    &all_candidates,
                    &selector.query,
                    &mut ground_truth_matcher,
                );
                assert_eq!(
                    selector.visible, expected,
                    "query completa {query:?}, parcial {:?}: o atalho divergiu do rerank completo",
                    selector.query
                );
            }
        }
    }

    #[test]
    fn respeita_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "ignorado.txt\n").unwrap();
        fs::write(dir.path().join("ignorado.txt"), "").unwrap();
        fs::write(dir.path().join("visivel.txt"), "").unwrap();

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);

        assert_eq!(names(&selector), vec!["visivel.txt"]);
    }

    #[test]
    fn ignora_git_e_target_mesmo_sem_gitignore_listando_eles() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git").join("HEAD"), "").unwrap();
        fs::create_dir(dir.path().join("target")).unwrap();
        fs::write(dir.path().join("target").join("bin"), "").unwrap();
        fs::write(dir.path().join("visivel.txt"), "").unwrap();

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);

        assert_eq!(names(&selector), vec!["visivel.txt"]);
    }

    #[test]
    fn mover_selecao_da_a_volta_nas_duas_pontas() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "").unwrap();
        fs::write(dir.path().join("b.txt"), "").unwrap();
        fs::write(dir.path().join("c.txt"), "").unwrap();

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);

        assert_eq!(selector.selected, 0);
        selector.move_selection(-1);
        assert_eq!(selector.selected, 2);
        selector.move_selection(1);
        assert_eq!(selector.selected, 0);
    }

    #[test]
    fn selected_path_resolve_contra_a_raiz() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "").unwrap();

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);

        assert_eq!(selector.selected_path().unwrap(), dir.path().join("a.txt"));
    }

    /// Repositório sintético de 50 mil arquivos (100 pastas de 500,
    /// uma forma mais realista que um único diretório enorme) — depois
    /// da varredura, filtrar por uma consulta não pode ter atraso
    /// perceptível. Counted, not timed: each key scores only the
    /// candidates the key before it left, never the 50,000 again.
    #[test]
    fn arvore_sintetica_de_50_mil_arquivos_filtra_sem_atraso_perceptivel() {
        let dir = tempfile::tempdir().unwrap();
        for folder in 0..100 {
            let folder_path = dir.path().join(format!("pasta{folder:03}"));
            fs::create_dir(&folder_path).unwrap();
            for file in 0..500 {
                fs::write(folder_path.join(format!("arquivo{file:04}.txt")), "").unwrap();
            }
        }

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![]);
        wait_for_scan(&mut selector);
        assert_eq!(names(&selector).len(), 50_000);

        // O custo de cada tecla é proporcional a quantos candidatos
        // ela precisa pontuar: o conjunto visível *antes* dela (não o
        // tamanho de `display`, que `rerank_narrowing` nem olha). Um
        // prefixo comum entre as próprias pastas sintéticas abaixo
        // (todas começam com "pasta0") significa que as primeiras
        // teclas ainda pontuam um conjunto grande — aí o teste só
        // confere uma regressão grosseira (ex.: voltar a pontuar os 50
        // mil de novo a cada tecla); a partir de um conjunto pequeno
        // (depois que "pasta042" já isolou uma única pasta), a
        // resposta tem que ser mesmo imperceptível.
        let mut query = String::new();
        let mut previous_visible = names(&selector).len();
        CANDIDATES_SCORED.with(|count| count.set(0));
        for c in "pasta042/arquivo0123".chars() {
            query.push(c);
            selector.push_char(c);
            let scored = CANDIDATES_SCORED.with(|count| count.replace(0));
            assert_eq!(
                scored, previous_visible,
                "key {query:?} scores the {previous_visible} candidates left, no more"
            );
            previous_visible = selector.visible_entries().count();
        }
        // "pasta042" leaves one folder: from then on a key scores a
        // few hundred candidates at most.
        assert!(previous_visible < 500, "{previous_visible}");
        assert_eq!(
            names(&selector).first().map(String::as_str),
            Some("pasta042/arquivo0123.txt")
        );
    }

    #[test]
    fn caminho_absoluto_fora_da_raiz_fica_absoluto_na_lista_inicial() {
        let dir = tempfile::tempdir().unwrap();
        let outside = PathBuf::from("/fora/da/raiz.txt");

        let mut selector = FileSelector::new(dir.path().to_path_buf(), vec![outside.clone()]);
        wait_for_scan(&mut selector);

        assert_eq!(selector.selected_path().unwrap(), outside);
    }
}
