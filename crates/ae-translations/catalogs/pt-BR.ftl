# pt-BR catalog — docs/decisions/0016-i18n.md. Every key here also
# exists in en.ftl (the reference catalog); a key missing here falls
# back to English at runtime (`Catalog::get`). The messages below
# stay in Portuguese — only this header comment is English.

window-split-review-refused = Não é possível dividir a janela de revisão.
window-close-only-window = Só há uma janela — nada para fechar.
key-reserved = Esta tecla está reservada: ainda não existe.
key-reserved-desc = { $does } (reservada)
window-close-last-split = A última janela do layout não pode ser fechada.
window-not-a-split = Não numa coluna lateral: ela não faz parte das divisões.
window-floating-not-a-split = Não numa janela flutuante: ela não faz parte do layout.
scratchpad-empty = O scratchpad está vazio: { $send } manda para lá o buffer desta janela.
scratchpad-sent = { $name } está no scratchpad: { $show } mostra.
scratchpad-review-refused = A revisão não pode ir para o scratchpad.
window-close-no-window = Não há janela ali.
window-toggle-axis-only-window = Só há uma janela — nada para inverter.
window-resize-no-border = Não há borda pra mover nesse eixo.

# Command descriptions (docs/decisions/0016-i18n.md §2) — same keys
# as en.ftl's own `command-desc-*` block; see that file's comment for
# what they're for.
command-desc-move-left = caractere anterior
command-desc-move-right = próximo caractere
command-desc-move-down = linha abaixo
command-desc-move-up = linha acima
command-desc-move-line-start = início da linha
command-desc-move-line-end = fim da linha
command-desc-move-buffer-start = início do arquivo
command-desc-move-buffer-end = fim do arquivo
command-desc-move-word-backward = palavra anterior
command-desc-move-word-forward = próxima palavra
command-desc-move-paragraph-forward = próximo parágrafo
command-desc-move-paragraph-backward = parágrafo anterior
command-desc-undo = desfazer
command-desc-line = linha
command-desc-page = página (meia tela)
command-desc-full-page = página (tela inteira)
command-desc-undo-to-saved = desfazer até o último salvamento
command-desc-redo = refazer
command-desc-redo-all = refazer tudo o que foi desfeito
command-desc-search-next = próxima ocorrência da última busca
command-desc-search-previous = ocorrência anterior da última busca
command-desc-move-line-down = mover a linha pra baixo
command-desc-move-line-up = mover a linha pra cima
command-desc-open-line-below = abrir uma linha abaixo
command-desc-open-line-above = abrir uma linha acima
command-desc-half-page-down = meia tela abaixo
command-desc-half-page-up = meia tela acima
command-desc-page-down = uma tela abaixo
command-desc-page-up = uma tela acima
command-desc-review-accept-rest = aceitar todos os trechos restantes
command-desc-review-reject-rest = rejeitar todos os trechos restantes
command-desc-invert-selections = inverter as seleções
command-desc-start-selection = marcar seleção
command-desc-select-all = selecionar tudo
command-desc-paste = colar
command-desc-repeat = repetir o último comando que alterou o texto
command-desc-search = buscar
command-desc-goto-line = ir para uma linha
command-desc-replace = buscar e substituir
command-desc-replace-next-field = próximo campo
command-desc-replace-previous-field = campo anterior
command-desc-replace-confirm = próximo campo, ou substituir tudo
command-desc-replace-step = confirmar um por um
command-desc-replace-toggle-regex = regex
command-desc-replace-cycle-case = maiúsculas
command-desc-replace-toggle-whole-word = palavra inteira
command-desc-replace-history-older = busca anterior
command-desc-replace-history-newer = busca seguinte
command-desc-replace-accept = substituir esta ocorrência
command-desc-replace-skip = pular esta ocorrência
command-desc-replace-next-match = próxima ocorrência
command-desc-replace-previous-match = ocorrência anterior
command-desc-replace-accept-rest = substituir todas as restantes
command-desc-replace-skip-rest = pular todas as restantes
command-desc-replace-back = voltar aos campos
command-desc-enter-insert = entrar no modo de inserção
command-desc-enter-visual = entrar no modo visual
command-desc-enter-sequential = modo sequencial
command-desc-list-commands = paleta de comandos
command-desc-open-command-line = linha de comando
command-desc-delete = apagar
command-desc-copy = copiar
command-desc-cut = recortar
command-desc-word = palavra
command-desc-paragraph = parágrafo
command-desc-go = ir para
command-desc-leader = líder
command-desc-split = dividir
command-desc-windows = janelas
command-desc-list = listas
command-desc-opposite = não
command-desc-windows-not = não
command-desc-close = fechar uma janela
command-desc-char-left = até aqui, pra trás
command-desc-char-right = até aqui
command-desc-line-start = até o início da linha
command-desc-line-end = até o fim da linha
command-desc-line-down = a linha atual e a de baixo
command-desc-line-up = a linha atual e a de cima
command-desc-buffer-end = até o fim do arquivo
command-desc-buffer-start = até o início do arquivo
command-desc-word-backward = até a palavra anterior
command-desc-word-forward = até a próxima palavra
command-desc-paragraph-forward = até o próximo parágrafo
command-desc-paragraph-backward = até o parágrafo anterior
command-desc-current-line = a linha atual
command-desc-whole-buffer = o arquivo inteiro
command-desc-save = salvar
command-desc-quit = sair do editor
command-desc-open-file = abrir arquivo
command-desc-list-buffers = lista de buffers
command-desc-switch-buffer = o buffer anterior, e de volta (desta janela)
command-desc-close-buffer = fechar o buffer atual
command-desc-reload-buffer = recarregar o buffer a partir do disco
command-desc-time = tempo (checkpoints e histórico)
command-desc-checkpoint-new = novo checkpoint
command-desc-list-checkpoints = listar checkpoints
command-desc-checkpoint-diff = diff entre checkpoints
command-desc-checkpoint-restore = restaurar checkpoint
command-desc-checkpoint-blame = autoria (histórico do arquivo)
command-desc-history-delete = apagar histórico do projeto
command-desc-list-messages = histórico de mensagens
command-desc-review-open = revisar a sessão de IA mais recente
command-desc-list-hunks = revisar — escolher o checkpoint
command-desc-dismiss-notifications = dispensar notificações
command-desc-do-not-disturb = não perturbe
command-desc-go-to-agent = ir ao terminal do agente
command-desc-sponsor = como apoiar o ae
command-desc-intro = mostrar a tela inicial
command-desc-config = mudar as opções do config.toml
command-desc-review = revisão
command-desc-review-accept = aceitar o trecho
command-desc-review-reject = rejeitar o trecho
command-desc-review-next-hunk = próximo trecho
command-desc-review-prev-hunk = trecho anterior
command-desc-review-next-file = próximo arquivo
command-desc-review-prev-file = arquivo anterior
command-desc-hunk = trecho
command-desc-file = arquivo
command-desc-hunk-forward = até o próximo trecho
command-desc-hunk-backward = até o trecho anterior
command-desc-file-forward = até o próximo arquivo
command-desc-file-backward = até o arquivo anterior
command-desc-goto-hunk = ir até o trecho atual
command-desc-toggle-wrap = ligar/desligar a quebra de linha visual
command-desc-evaluate = avaliar Ashilla
command-desc-evaluate-expression = avaliar a expressão no cursor
command-desc-evaluate-buffer = avaliar o buffer inteiro
command-desc-evaluate-selection = avaliar a seleção
command-desc-scratch = um buffer para experimentar Ashilla
command-desc-janela = janela (dividir, fechar, redimensionar)
command-desc-split-left = dividir à esquerda
command-desc-split-right = dividir à direita
command-desc-split-below = dividir embaixo
command-desc-split-above = dividir acima
command-desc-close-window = fechar esta janela
command-desc-close-window-left = fechar a janela à esquerda
command-desc-close-window-right = fechar a janela à direita
command-desc-close-window-down = fechar a janela abaixo
command-desc-close-window-up = fechar a janela acima
command-desc-close-window-1 = fechar a janela 1
command-desc-close-window-2 = fechar a janela 2
command-desc-close-window-3 = fechar a janela 3
command-desc-close-window-4 = fechar a janela 4
command-desc-close-window-5 = fechar a janela 5
command-desc-close-window-6 = fechar a janela 6
command-desc-close-window-7 = fechar a janela 7
command-desc-close-window-8 = fechar a janela 8
command-desc-close-window-9 = fechar a janela 9
command-desc-focus-window-1 = ir para a janela 1
command-desc-focus-window-2 = ir para a janela 2
command-desc-focus-window-3 = ir para a janela 3
command-desc-focus-window-4 = ir para a janela 4
command-desc-focus-window-5 = ir para a janela 5
command-desc-focus-window-6 = ir para a janela 6
command-desc-focus-window-7 = ir para a janela 7
command-desc-focus-window-8 = ir para a janela 8
command-desc-focus-window-9 = ir para a janela 9
command-desc-list-lists = as listas
command-desc-list-windows = lista de janelas
command-desc-explain-keys = explicar teclas
command-desc-help = o manual das teclas
command-desc-help-command = explicar um comando
command-desc-only-window = fechar as outras janelas
command-desc-reopen-window = reabrir a última janela fechada
command-desc-equalize-windows = igualar os tamanhos das janelas
command-desc-grow-window = aumentar esta janela
command-desc-shrink-window = diminuir esta janela
command-desc-zoom-window = ampliar esta janela (tela cheia)
command-desc-toggle-split-axis = inverter esta divisão entre lado a lado e empilhada
command-desc-scratchpad-show = mostrar ou esconder o scratchpad
command-desc-scratchpad-send = mandar este buffer para o scratchpad
command-desc-scratchpad-return = trazer o buffer do scratchpad de volta para esta janela
command-desc-resize-shrink-width = diminuir a largura
command-desc-resize-grow-width = aumentar a largura
command-desc-resize-grow-height = aumentar a altura
command-desc-resize-shrink-height = diminuir a altura
command-desc-selections = seleções
command-desc-add-cursor-below = adicionar um cursor abaixo
command-desc-add-cursor-above = adicionar um cursor acima
command-desc-select-next-occurrence = selecionar a próxima ocorrência
command-desc-rotate-primary-forward = próxima seleção vira a principal
command-desc-rotate-primary-backward = seleção anterior vira a principal
command-desc-remove-primary-selection = remover a seleção principal
command-desc-keep-primary-selection = manter só a seleção principal
command-desc-select-matches = selecionar as ocorrências de um padrão
command-desc-keep-matching-selections = manter as seleções que casam com um padrão
command-desc-remove-matching-selections = remover as seleções que casam com um padrão
command-desc-select-all-occurrences = selecionar todas as ocorrências
command-desc-split-selections-into-lines = dividir as seleções em linhas
command-desc-focus-window-left = ir para a janela à esquerda
command-desc-focus-window-right = ir para a janela à direita
command-desc-focus-window-down = ir para a janela abaixo
command-desc-focus-window-up = ir para a janela acima

# ae-keys::KeymapError — same keys as en.ftl's own block; see that
# file's comment for what they're for.
keymap-error-toml = keymap malformado: { $details }
keymap-error-invalid-key = tecla inválida no keymap: { $key }
keymap-error-unknown-action = ação desconhecida no keymap: { $name }
keymap-error-unknown-object = objeto desconhecido no keymap: { $name }
keymap-error-unknown-command = [aliases] ou [former-names] aponta pra um comando que não existe: { $name }
keymap-error-alias-shadows-command = [aliases] ou [former-names] não pode usar { $name }: já é o nome de um comando existente
keymap-error-prefix-loop = o prefixo { $name } abre a si mesmo

# ae_config::ConfigErrorKind — same keys as en.ftl's own block; see
# that file's comment for what they're for.
config-error-invalid-toml = TOML inválido: { $details }
config-error-missing-value = esperava um valor depois de =
config-error-unknown-key = chave desconhecida: { $key }
config-error-project-only-option = a opção { $key } só vale na configuração do usuário, não no projeto
config-error-read-failed = não foi possível ler: { $details }
config-error-internal-merge-error = erro interno ao combinar o keymap: { $details }
config-error-system-prefixes-table-leftover = [system_prefixes] não é mais lido — as teclas de histórico saíram de Ctrl+t pra [prefixes.time], aberto por "@" (docs/keys.md §5.14)
config-error-resize-table-leftover = [resize] não é mais lido — o modo redimensionar acabou; "# +" e "# -" redimensionam a janela (crates/zigen/SPEC.md §5.8)
config-error-commands-table-leftover = [commands] não é mais lido daqui — descrições de comando agora vêm de ~/.config/ae/i18n/<idioma>.ftl (docs/decisions/0016-i18n.md)
config-error-renamed-action = nome antigo { $old }, use { $new }
config-error-switch-buffer-now = switch-buffer agora troca pro buffer anterior; a lista é list-buffers
config-error-expected-table-at-root = esperava uma tabela na raiz
config-error-unknown-theme-scope = escopo de tema desconhecido: { $scope } (veja docs/decisions/0010-destaque-de-sintaxe.md)
config-error-expected-style-table = { $scope }: esperava uma tabela de estilo (fg/bg/bold/italic/underline/reverse)
config-error-unknown-style-field = { $scope }.{ $field }: campo de estilo desconhecido (use fg, bg, bold, italic, underline ou reverse)
config-error-expected-color-text = { $scope }.{ $field }: esperava um texto
config-error-expected-style-bool = { $scope }.{ $field }: esperava um booleano
config-error-invalid-hex-color = { $scope }.{ $field }: esperava uma cor no formato "#RRGGBB", recebeu { $value }
config-error-reserved-color = o escopo { $scope } do tema usa uma cor reservada pra estado (#{ $hex }) — ver docs/decisions/0010-destaque-de-sintaxe.md §4
config-error-suggestion = (você quis dizer { $name }?)
config-error-window-rule-expected-tables = window_rule: esperava tabelas, cada uma sob [[window_rule]]
config-error-window-rule-unknown-field = window_rule: campo desconhecido: { $field }
config-error-window-rule-unknown-value = window_rule.{ $field }: valor desconhecido { $value } — use um destes: { $known }
config-error-window-rule-buffer-name = window_rule.buffer: { $value } não é um buffer que o ae ou um pacote abre — escreva o nome como aparece, *review*
config-error-window-rule-buffer-and-kind = window_rule: buffer e kind juntos — use só um
config-error-window-rule-no-buffer-or-kind = window_rule: falta buffer ou kind
config-error-window-rule-missing-open = window_rule: falta open
config-error-window-rule-missing-edge = window_rule: open = "side" precisa de edge, "left" ou "right"
config-error-window-rule-unused-field = window_rule: open = "{ $open }" não usa { $field }
config-error-window-rule-review-in-scratchpad = window_rule: a revisão não pode ir para o scratchpad
config-error-window-rule-never-matches = window_rule: esta regra nunca vale — a da linha { $line } já pega os buffers dela

# ae_config::OptionProblem — mesmas chaves do bloco de en.ftl.
config-error-expected-bool = { $key }: esperava um booleano (true ou false)
config-error-expected-int = { $key }: esperava um número inteiro
config-error-int-out-of-range = { $key }: esperava um número entre { $min } e { $max }, recebeu { $value }
config-error-expected-string = { $key }: esperava um texto
config-error-expected-string-list = { $key }: esperava uma lista de textos
config-error-unknown-keyboard-layout = { $key }: layout de teclado desconhecido { $value } — use "qwerty" ou "qwerty-abnt"
config-error-unknown-wrap-value = { $key }: valor desconhecido { $value } — use "auto", "on" ou "off"
config-error-unknown-language = { $key }: idioma desconhecido { $value } — use { $supported }
config-error-unknown-theme = { $key }: tema desconhecido { $value } — use "fossa" ou "fossa-matrix"

# Mesmas chaves do bloco de en.ftl — paleta & linha de comando
# direta (PR 4a).
ashilla-failed = Ashilla: { $error }
ashilla-bug = o Ashilla parou num bug da VM, e a sua sessão recomeçou: { $error }
ashilla-init-failed = init.ashl: { $error }
ashilla-init-reloaded = init.ashl recarregado: { $count } comando(s)
ashilla-pasted-failed = Ashilla, expressão { $number } de { $count }, { $expression }: { $error }
ashilla-not-here = , avalia Ashilla: só num buffer .ashl ou no *scratch*
ashilla-nothing-at-cursor = Nenhuma expressão no cursor.
scratch-intro = ;; scratch: Ashilla que não é salvo. Digite uma expressão e aperte , ,
palette-group-yours = Seus (init.ashl)
ashilla-value-in-buffer = o valor está em *ashilla*
command-line-shell-not-implemented = o executor de comandos com proveniência ainda não existe
command-line-ai-not-implemented = a IA ainda não existe
command-line-unknown-command = comando desconhecido: "{ $typed }"

goto-invalid-line-number = Número de linha inválido.

arg-kind-path = caminho
arg-kind-checkpoint = checkpoint existente
arg-kind-number = número
arg-kind-duration = tempo, como 30m ou 1h30m
arg-kind-free-text = texto
arg-kind-enum = um destes valores

arg-name-line = linha
arg-name-time = por
arg-name-name = nome
arg-name-checkpoint = checkpoint
arg-name-pattern = padrão

# Mesmas chaves do bloco de en.ftl — buffers e arquivos (PR 4a).
buffer-no-file-given = Nenhum arquivo informado.
buffer-open-not-utf8 = '{ $path }' não é UTF-8 válido.
buffer-open-error = Erro ao abrir '{ $path }': { $error }
buffer-folder-missing = a pasta { $folder } não existe
buffer-selector-no-file-found = Nenhum arquivo encontrado.
buffer-no-previous = Nenhum buffer anterior nesta janela.
list-title-list-buffers = buffers
buffer-list-empty = nenhum buffer bate
list-title-list-windows = janelas
window-list-empty = nenhuma janela bate
list-title-list-lists = listas
list-list-empty = nenhuma lista bate
buffer-close-unsaved-confirm = { $name } tem alterações não salvas — { $close } de novo fecha sem salvar.
buffer-quit-unsaved-confirm = Alterações não salvas em: { $names } — { $quit } de novo sai sem salvar, { $save } salva o buffer atual
buffer-read-only = Buffer somente leitura.
buffer-save-overwrite-confirm = { $name } mudou no disco desde a última leitura — { $save } de novo sobrescreve, { $reload } recarrega.
buffer-save-ok = Salvo.
buffer-save-no-name = Sem nome de arquivo; nada para salvar.
buffer-save-error = Erro ao salvar: { $error }
buffer-save-folder-missing = Não salvo: a pasta { $folder } não existe.
buffer-save-permissions-not-kept = Não foi possível manter as permissões: { $original } virou { $new }.
buffer-save-permissions-refused = não é possível manter as permissões, e o arquivo novo ficaria mais aberto ({ $new }) que o original ({ $original })
buffer-reload-confirm = { $name } tem alterações não salvas — { $reload } de novo descarta e recarrega.
buffer-reload-ok = Recarregado.
buffer-reload-already-synced = Já estava sincronizado com o disco.
buffer-reload-error = Erro ao recarregar: { $error }
buffer-external-change-pending = { $file } mudou no disco, e você tem edições não salvas nele
buffer-external-change-auto-reloaded = { $file } mudou no disco e foi recarregado
buffer-external-change-reload-failed = { $file } mudou no disco, mas não foi possível recarregar: { $error }
buffer-undo-none = Nada para desfazer.
buffer-undo-to-saved-none = Nada para desfazer até o último salvamento.
buffer-redo-none = Nada para refazer.
search-none-yet = Nenhuma busca feita ainda.
search-no-match = Nenhuma ocorrência de "{ $query }".
buffer-confirm-delete-whole = Apagar o arquivo inteiro? Repita para confirmar.
buffer-confirm-cut-whole = Recortar o arquivo inteiro? Repita para confirmar.
config-saved-and-reloaded = Salvo e configuração recarregada.
config-saved-and-reloaded-with-warnings = Salvo e configuração recarregada. Aviso(s) — { $warnings }
config-saved-not-reloaded = Salvo, mas a configuração não foi recarregada — { $errors }
mode-visual = VISUAL
mode-insert = INSERIR
mode-review = REVISÃO
mode-sequential = SEQ
agent-state-asks = pede
agent-state-stopped = parou
status-zoom = zoom
echo-agent-waits = { $agent } espera
echo-answer-there = responda no terminal dele
echo-review = revisar
echo-undo = desfaz
hint-cancel = cancela
buffer-unnamed = [sem nome]
selections-only-one = Só uma seleção — nada a remover.
selections-no-line-below = Não há linha abaixo pra pôr um cursor.
selections-no-line-above = Não há linha acima pra pôr um cursor.
selections-no-word = Nenhuma palavra sob o cursor.
selections-all-occurrences = Todas as ocorrências já estão selecionadas.
status-selections = { $count } sel
selections-too-many = Mais de { $limit } seleções — estreite a seleção antes.
selections-no-match = Nenhuma ocorrência — as seleções não mudaram.
selections-none-left = Não sobraria nenhuma seleção.
selections-none = Não há seleções para usar.
selections-prompt-select = selecionar
selections-prompt-keep = manter
selections-prompt-remove = remover
selections-prompt-select-count = { $count ->
    [one] 1 seleção
   *[other] { $count } seleções
}
selections-prompt-keep-count = mantém { $kept } de { $total }
selections-prompt-remove-count = remove { $removed } de { $total }

# Checkpoints e histórico (@ n/=/-/r/z, * @) — PR 4b.
history-not-available = Histórico não disponível.
checkpoint-pre-restore-name = antes de restaurar { $name }
checkpoint-pre-restore-unknown = antes de restaurar um checkpoint
checkpoint-session-name = antes da sessão de { $agent }
checkpoint-label-with-time = { $label } ({ $timestamp })
history-error-no-file-name-to-write = O caminho não tem nome de arquivo para gravar.
history-error-no-file-name-to-trash = O caminho não tem nome de arquivo, então não pode ir para a lixeira.
history-error-checkpoint-not-found = Não há checkpoint { $id }.
history-error-home-not-set = A variável de ambiente HOME não está definida.
history-error-unresolvable-path = Não foi possível resolver o caminho.
checkpoint-no-name-given = Nenhum nome informado.
checkpoint-no-tracked-files = Nenhum arquivo rastreado ainda.
checkpoint-create-error = Erro ao criar checkpoint: { $error }
checkpoint-created = Checkpoint "{ $name }" criado com { $count ->
        [0] nenhum arquivo
        [one] 1 arquivo
       *[other] { $count } arquivos
    }.
checkpoint-created-excluded = Ficaram de fora do conteúdo: { $excluded }.
checkpoint-excluded-too-large = grande demais
checkpoint-excluded-not-utf8 = não-UTF8

checkpoint-list-empty = Nenhum checkpoint ainda.
checkpoint-list-error = Erro ao listar checkpoints: { $error }
list-title-list-checkpoints = checkpoints
checkpoint-kind-automatic = automático
checkpoint-kind-named = nomeado

checkpoint-diff-need-two = É preciso pelo menos dois checkpoints pra comparar.
checkpoint-diff-empty = Nenhuma diferença.
checkpoint-diff-error = Erro ao gerar diff: { $error }
checkpoint-diff-title = Diff: { $from } → { $to } — qualquer tecla fecha
checkpoint-diff-now-title = Diff: { $from } → agora — qualquer tecla fecha
checkpoint-diff-now-empty = Nada mudou desde este checkpoint.
checkpoint-list-no-match = Nenhum checkpoint corresponde.

checkpoint-blame-empty = Nenhuma edição registrada para { $file }.
checkpoint-blame-error = Erro ao ler histórico: { $error }
checkpoint-blame-title = Autoria: { $file } — qualquer tecla fecha

checkpoint-not-found-by-id = Checkpoint não encontrado: { $id }
checkpoint-no-checkpoint-given = Nenhum checkpoint informado.
checkpoint-not-found-by-query = Nenhum checkpoint encontrado para "{ $query }".
checkpoint-restore-confirm-unsaved = Sem salvar: { $files }.
checkpoint-restore-confirm-untracked = Não rastreados por este checkpoint, vão pro original ou pra lixeira: { $files }.
checkpoint-restore-confirm-suffix = { $key } de novo com o mesmo nome confirma.
checkpoint-restore-confirm-again = { $key } de novo confirma.
checkpoint-restore-done = Restaurado o checkpoint "{ $name }" ({ $count ->
        [0] nenhum arquivo
        [one] 1 arquivo
       *[other] { $count } arquivos
    }).
checkpoint-restore-trashed = Pra lixeira (não faziam parte deste checkpoint): { $files }.
checkpoint-restore-skipped = Ficaram de fora (sem conteúdo guardado): { $files }.
checkpoint-restore-failed = FALHARAM: { $details }.

history-deleted = Histórico apagado.
history-delete-wrong-confirmation = Confirmação incorreta — histórico não foi apagado.

# O rótulo da margem, no fim da linha do cursor: "◆ claude-code · sessão
# a1b2 · há 4 min · ● não revisado".
line-label-to-review = não revisado
author-session = sessão { $session }
ago-now = agora há pouco
ago-minutes = há { $count } min
ago-hours = há { $count } h
ago-days = { $count ->
        [one] há 1 dia
       *[other] há { $count } dias
    }

# Rótulos de autor/evidência (checkpoints, autoria, cabeçalhos da
# revisão) — chaves pequenas, encaixadas na frase de quem chama
# direto no Rust, não como placeable do Fluent, porque a lista de
# autores de um trecho tem tamanho variável em tempo de execução
# (ADR 0016 §2, padrão 3).
author-you = você
author-ai = IA ({ $agent })
author-ai-with-session = IA ({ $agent }, sessão { $session })
author-extension = extensão ({ $name })
author-external = externo
author-unknown = autoria desconhecida
authors-mixed = misto ({ $parts })
evidence-confirmed = confirmada
evidence-unknown = desconhecida

# Revisão (@ h, * h, g h, Esc, u) — PR 4b.
review-no-ai-session = Nenhuma sessão de IA pra revisar ainda.
review-live-update = revisão atualizada: { $sign }{ $count ->
        [one] { $count } trecho
       *[other] { $count } trechos
    }
review-no-hunk-under-cursor = Nenhum trecho sob o cursor.
review-hunk-accepted = Trecho aceito.
review-nothing-left = Nenhum trecho restante pra decidir.
review-rest-accepted = { $count ->
        [one] 1 trecho aceito.
       *[other] { $count } trechos aceitos.
    }
review-rest-rejected = { $count ->
        [one] 1 trecho rejeitado.
       *[other] { $count } trechos rejeitados.
    }
review-rest-unsaved = Alterações não salvas em { $files }.
review-rest-refused = { $count ->
        [one] 1 trecho recusado
       *[other] { $count } trechos recusados
    }, mudou desde a revisão ou não deu pra gravar: { $files }.
review-file-gone = '{ $file }' não existe mais.
review-file-changed-since-review = '{ $file }' já mudou desde a revisão — rejeitar recusado.
review-save-error = Erro ao gravar '{ $file }': { $error }
review-reject-unsaved = Trecho rejeitado; arquivo com alterações não salvas.
review-reject-saved = Trecho rejeitado e salvo.
review-removed-file-no-destination = Arquivo removido — não há onde ir; rejeitar recria o arquivo.
list-title-list-hunks = revisão
review-summary = Revisão — { $files ->
        [0] nenhum arquivo
        [one] 1 arquivo
       *[other] { $files } arquivos
    }{ $removed_note }, { $total ->
        [0] nenhum trecho
        [one] 1 trecho
       *[other] { $total } trechos
    }, { $reviewed ->
        [0] nenhum já revisado
        [one] 1 já revisado
       *[other] { $reviewed } já revisados
    }
review-removed-count = { $count ->
        [one] 1 removido
       *[other] { $count } removidos
    }
review-empty = Nenhuma diferença pra revisar.
# Once this review session decided every hunk. The counts are this
# session's, not the checkpoint's.
review-done-accepted = { $accepted ->
        [one] 1 trecho aceito
       *[other] { $accepted } trechos aceitos
    } — nada mais pra revisar
review-done-rejected = { $rejected ->
        [one] 1 trecho rejeitado
       *[other] { $rejected } trechos rejeitados
    } — nada mais pra revisar
review-done-both = { $accepted ->
        [one] 1 trecho aceito
       *[other] { $accepted } trechos aceitos
    }, { $rejected ->
        [one] 1 rejeitado
       *[other] { $rejected } rejeitados
    } — nada mais pra revisar
review-hunk-removed-file = { $file }  arquivo removido  { $authors }
review-hunk-at = { $file }:{ $line }  { $authors }
review-marker-reviewed = [revisado]
review-marker-rejected = [rejeitado]
review-list-title = trechos da sessão
review-list-count = { $count } · { $files ->
        [one] 1 arquivo
       *[other] { $files } arquivos
    }
review-removed-file = arquivo removido
review-about-multi-cursor = vários cursores
review-key-accept = aceita
review-key-reject = desfaz
review-key-accept-rest = aceita o resto
review-key-reject-rest = desfaz o resto
review-key-next-hunk = próximo
review-key-prev-hunk = anterior
review-key-next-file = próximo arquivo
review-key-goto = ir até lá
review-key-exit = sai
review-action-blocked = Ação não disponível na revisão.

# Review groups (docs/decisions/0017-search-and-replace.md §7): one
# header for every hunk of one journal group — a replace, an undo of one.
review-group-replace = substituir '{ $removed }' → '{ $inserted }' · { $count ->
        [0] nenhuma ocorrência
        [one] 1 ocorrência
       *[other] { $count } ocorrências
    } · { $authors }
review-group-replace-varied = substituir · { $count ->
        [0] nenhuma ocorrência
        [one] 1 ocorrência
       *[other] { $count } ocorrências
    } · { $authors }
review-group-other = { $command } · { $count ->
        [0] nenhuma mudança
        [one] 1 mudança
       *[other] { $count } mudanças
    } · { $authors }
review-group-mixed = vários cursores · { $count ->
        [0] nenhuma mudança
        [one] 1 mudança
       *[other] { $count } mudanças
    } · { $authors }
review-group-hunk-at = · linha { $line }
review-group-accepted = { $count ->
        [one] 1 trecho aceito.
       *[other] { $count } trechos aceitos.
    }
review-group-reject-saved = { $count ->
        [one] 1 trecho rejeitado e salvo.
       *[other] { $count } trechos rejeitados e salvos, como uma mudança só.
    }
review-group-reject-unsaved = { $count ->
        [one] 1 trecho rejeitado; arquivo com alterações não salvas.
       *[other] { $count } trechos rejeitados como uma mudança só; arquivo com alterações não salvas.
    }

# Rótulos de prompt pra checkpoints/histórico (@ n/r/z) — PR 4b.
# history-delete-confirm-word é a palavra de onde o prompt e a
# conferência em `App::confirm_delete_history` resolvem as duas,
# então nunca ficam fora de sincronia (revisão da PR 7); "delete"
# também é sempre aceito, em qualquer idioma, pra quem já está com a
# interface em inglês nunca precisar digitar uma palavra de outra
# língua.
prompt-checkpoint-name = Nome do checkpoint
prompt-restore-checkpoint = Restaurar checkpoint (nome ou id)
prompt-delete-history-confirm = Apagar todo o histórico deste projeto — digite "{ $word }" para confirmar
history-delete-confirm-word = apagar
prompt-create-folder = { $folder } não existe — criar e salvar? [s/N]

message-history-empty = Nenhuma mensagem ainda.

# Dicas which-key, acabamento da paleta/linha de comando e do
# seletor de arquivos (ui.rs — PR 5). O separador "  »  " fica em
# Rust, não aqui: um espaço à direita dentro de uma mensagem Fluent é
# cortado, e a posição do cursor depois do rótulo depende da
# contagem exata de caracteres (`palette_prompt`/
# `file_selector_prompt`).
list-title-list-commands = comandos
list-title-list-messages = mensagens
# The palette that only says what a command does (? Space).
palette-explain-prompt = explicar um comando
palette-empty = nenhum comando encontrado
# The palette's sections: the commands used lately, then one per group
# of `crates/zigen/keymap/groups.toml`.
palette-group-recent = recentes
palette-group-movement = movimento
palette-group-editing = edição
palette-group-selections = seleções
palette-group-windows = janelas
palette-group-buffers = buffers e arquivos
palette-group-history = histórico e revisão
palette-group-system = sistema
file-selector-prompt = arquivos
file-selector-scanning = procurando…
file-selector-empty = nenhum arquivo encontrado

# Os `prompt_label` que faltavam (ui.rs — PR 5); o resto já passou
# pelo catálogo na PR 4b, acima.
prompt-search = Buscar
prompt-goto-line = Ir para linha

# `ae history <subcomando>` (history_cli.rs — PR 6). "originals"/
# "last_saves" (o placeable `source`) são os nomes das pastas no
# disco, nunca traduzidos — mesmo motivo de nomes de evento como
# "SessionStart" abaixo não serem.
history-unknown-subcommand = ae history: subcomando desconhecido: { $name }
history-prune-usage = uso: ae history prune
history-prune-unknown-option = ae history prune: opção desconhecida: { $name }
history-prune-running = outra poda deste histórico está em andamento; nada a fazer.
history-pruned-nothing = nada a podar.
# One line, also in "* >": what was freed, then the rest if there is any.
history-pruned = histórico podado: { $size } liberados
history-pruned-checkpoints = { $count ->
        [one] 1 checkpoint antigo removido
       *[other] { $count } checkpoints antigos removidos
    }
history-still-over-limit = ainda acima de { $limit }: só restam checkpoints nomeados e os de sessões abertas
history-prune-keys-usage = uso: ae history prune-keys [--yes]
    ae history prune-keys --json
history-prune-keys-unknown-option = ae history prune-keys: opção desconhecida: { $name }
history-prune-keys-json-only-lists = com --json, ae history prune-keys só lista: --yes não tem o que confirmar
history-prune-reason-relative = relativa
history-prune-reason-outside-root = fora da raiz
history-prune-keys-none-invalid = nenhuma chave inválida pra este projeto ({ $root }) em originals/ ou last_saves/.
history-prune-keys-invalid-header = chaves de histórico inválidas pra este projeto ({ $root }):
history-prune-keys-row =   [{ $source }] { $path } ({ $reason })
history-prune-keys-would-remove = { $count ->
        [one] 1 registro seria removido de originals/ ou last_saves/ — journal.jsonl e os objetos guardados continuam intactos; nenhuma edição é desfeita.
       *[other] { $count } registros seriam removidos de originals/ ou last_saves/ — journal.jsonl e os objetos guardados continuam intactos; nenhuma edição é desfeita.
    }
history-prune-keys-no-tty = sem terminal interativo e sem --yes: nada removido.
history-prune-keys-confirm-prompt = remover estes registros? [s/N]
history-prune-keys-cancelled = cancelado — nada removido.
history-prune-keys-removed = { $count ->
        [one] 1 registro removido.
       *[other] { $count } registros removidos.
    }

# `ae --check-config` (main.rs — PR 6); os próprios erros/avisos já
# passam pela `ConfigError::catalog_key` via `config_render`
# (docs/decisions/0016-i18n.md §2) — isto aqui é só a moldura ao
# redor.
check-config-valid = Configuração válida.
config-invalid-using-default = Configuração inválida, usando o padrão — { $details }
key-system-emergency = Teclas de emergência: enter escreve, esc para, p paleta, > linha de comando, ctrl+s salva, ctrl+q sai — o sistema de teclas não carregou: { $details }

# What the rename from "nas" moved or left behind (rename.rs,
# docs/decisions/0024-the-name.md) — each told once.
rename-moved = O nas agora é ae: { $old } foi movido para { $new }
rename-both-exist = { $old } e { $new } existem: usando { $new }, o antigo não foi tocado
rename-move-failed = Não foi possível mover { $old } para { $new }, ele continua onde está: { $error }
rename-old-variable = { $old } agora é { $new }; o nome antigo ainda funciona por enquanto

# `ae --permissions` (main.rs — PR 6). "write-file"/"shell"/
# "network", os próprios campos da política, ficam sem tradução — são
# ecoados na mesma sintaxe `chave = valor` que permissions.toml usa,
# pra poder ser colado de volta no arquivo.
permissions-project-not-identified = não foi possível identificar o projeto (sem $HOME definido?)
permissions-file-path = Arquivo de política: { $path }
permissions-file-created = Criado agora — tudo negado até você liberar algo nele.
permissions-file-invalid = arquivo inválido, tudo negado até ser corrigido: { $error }

# `ae hooks <subcomando>` (hooks_install.rs — PR 6). Nomes de evento
# (`SessionStart`/`PreToolUse`/`PostToolUse`, o placeable `$name` nas
# duas chaves `hooks-status-event-*`) nunca são traduzidos, mesmo
# motivo de "originals"/"last_saves" acima — é o próprio vocabulário
# dos hooks do Claude Code, não moldura de interface.
hooks-scope-personal = pessoal
hooks-scope-shared = compartilhado
hooks-scope-user = usuário
hooks-unknown-subcommand = ae hooks: subcomando desconhecido: { $name }
hooks-usage = uso: ae hooks <install|uninstall|status> [--shared|--user] [--yes]
    ae hooks status --json
hooks-unknown-option = ae hooks: opção desconhecida: { $name }
hooks-status-folder-from-variable = Pasta do Claude Code: { $path } (de { $variable })
hooks-status-folder-default = Pasta do Claude Code: { $path } ({ $variable } não está definida)
hooks-status-header = { $scope } ({ $path }):
hooks-status-pending = hook_pending/: { $count ->
        [0] nenhum pendente
        [one] 1 pendente
       *[other] { $count } pendentes
    }
hooks-status-not-found =   não existe
hooks-status-unexpected-structure =   estrutura inesperada (esperava um objeto no topo)
hooks-status-invalid-json =   JSON inválido
hooks-status-no-ae-hooks =   sem hooks do ae
hooks-status-path-matches = confere
hooks-status-path-differs = diferente
hooks-status-binary-exists = existe
hooks-status-binary-not-found = não encontrado
hooks-status-event-row =   { $name }: caminho do binário { $path_status } ao atual, binário { $binary_status }
hooks-status-event-missing =   { $name }: faltando
hooks-status-event-outdated =   { $name }: desatualizado, ainda chama nas hook — rode ae hooks install
hooks-invalid-json-untouched = { $path }: JSON inválido, arquivo não tocado — { $error }
hooks-error-hooks-not-object = "hooks" não é um objeto
hooks-error-event-not-array = "hooks.{ $event }" não é uma lista
hooks-error-group-not-object = uma entrada de "hooks.{ $event }" não é um objeto
hooks-error-group-hooks-not-array = "hooks" dentro de "hooks.{ $event }" não é uma lista
hooks-unexpected-top-level = { $path }: esperava um objeto JSON no topo, arquivo não tocado
hooks-structural-error = { $path }: { $error }, arquivo não tocado
hooks-install-no-changes = já instalado em { $path } — sem mudanças.
hooks-uninstall-not-found = { $path } não existe — nada a remover.
hooks-uninstall-no-ae-hooks = sem hooks do ae em { $path } — nada a remover.
hooks-written = gravado em { $path }.
hooks-diff-current = { $path } (atual)
hooks-diff-proposed = { $path } (proposto)
hooks-no-tty = sem terminal interativo e sem --yes: nada gravado em { $path }.
hooks-confirm-write-prompt = gravar em { $path }? [s/N]
hooks-cancelled = cancelado — nada gravado.
hooks-gitignore-warning = aviso: { $path } não parece estar no .gitignore deste projeto — considere adicioná-lo, pra não acabar versionando um caminho de binário específico desta máquina.

# Search and replace (docs/decisions/0017-search-and-replace.md).
replace-error-empty-pattern = nada pra buscar
replace-error-invalid-regex = regex inválida: { $detail }
replace-error-unknown-group = a substituição usa o grupo { $group }, que o padrão não tem

# O prompt de substituir (`Espaço r`, `>replace`) — docs/decisions/
# 0017-search-and-replace.md §1/§4.
replace-prompt-label = substituir
replace-option-regex = regex
replace-option-case = maiúsculas: { $mode }
replace-case-smart = auto
replace-case-sensitive = exatas
replace-case-insensitive = ignorar
replace-option-word = palavra
replace-option-in-selection = na seleção
replace-option-in-selections = em { $count } seleções
replace-option-next-field = substituição
replace-option-all = tudo
replace-option-step = um por um
replace-count = { $current } de { $total }
replace-count-capped = { $current } de { $total }+
replace-no-matches = nenhuma ocorrência
replace-step-progress = { $accepted ->
        [0] nenhuma aceita
        [one] 1 aceita
       *[other] { $accepted } aceitas
    }, { $skipped ->
        [0] nenhuma pulada
        [one] 1 pulada
       *[other] { $skipped } puladas
    }
replace-done = { $count ->
        [0] Nada foi substituído.
        [one] 1 ocorrência substituída.
       *[other] { $count } ocorrências substituídas.
    }
replace-done-step = { $count ->
        [0] Nada foi substituído ({ $total } puladas).
        [one] 1 de { $total } ocorrências substituída.
       *[other] { $count } de { $total } ocorrências substituídas.
    }
replace-read-only = Este buffer é somente leitura — nada pra substituir aqui.
buffer-read-only = Este buffer é somente leitura.
replace-sed-bad-delimiter = comece com um delimitador, como /padrão/substituição/flags
replace-sed-unknown-flag = flag desconhecida "{ $flag }" — r regex, c maiúsculas exatas, i ignorar maiúsculas, w palavra inteira
arg-name-expression = expressão

# Start screen (docs/keys.md, "Start screen").
start-screen-title = ae
start-screen-version = versão { $version }
start-screen-author = por 2gab
start-screen-license = o ae é software livre, GPL-3.0
start-screen-sponsor-heading = Patrocine o desenvolvimento do ae!
start-screen-type = digite
start-screen-enter = <Enter>
start-screen-sponsor = para apoiar o ae
start-screen-open-file = para abrir um arquivo
start-screen-palette = para todos os comandos
start-screen-command-line = para a linha de comando
start-screen-scratch = para experimentar Ashilla
start-screen-split = para dividir a janela
start-screen-review = para revisar as mudanças da IA
start-screen-quit = para sair
# The live line: every hunk is the agent's; only some are; none is known
# to be.
start-screen-pending = ● { $agent } · { $count ->
        [0] nenhum trecho para revisar
        [one] 1 trecho para revisar
       *[other] { $count } trechos para revisar
    }
start-screen-pending-partly = ● { $count ->
        [one] 1 trecho para revisar
       *[other] { $count } trechos para revisar
    } · { $by_agent } de { $agent }
start-screen-pending-unknown = ● { $count ->
        [one] 1 trecho para revisar
       *[other] { $count } trechos para revisar
    }

# The `sponsor` command's read-only page.
sponsor-title = Como apoiar o ae
sponsor-intro = O ae é software livre, feito em público. Qualquer uma destas ajuda:
sponsor-star = Dê uma estrela no repositório: { $url }
sponsor-issues = Relate problemas e sugira ideias: { $url }/issues
sponsor-contribute = Contribua com código: leia o CONTRIBUTING.md do repositório e abra um pull request.
sponsor-coming-soon = O patrocínio chega em breve: { $url }

# What each key means on its own (crates/zigen/keymap/radicals.toml), for
# "? d -". The last five wrap a meaning: Shift, Alt and Ctrl are told by
# what they do to a key, and a verb and a unit wait for more keys.
radical-left = esquerda
radical-right = direita
radical-down = para baixo
radical-up = para cima
radical-far-right = o extremo da direita
radical-word = palavra
radical-paragraph = parágrafo
radical-hunk = trecho alterado
radical-file = arquivo
radical-line = linha
radical-page = página
radical-all = tudo
radical-agent = agente
radical-number = esse número
radical-delete = apagar
radical-copy = copiar
radical-cut = recortar
radical-select = selecionar
radical-paste = colar
radical-undo = desfazer
radical-repeat = repetir
radical-enter = seguir em frente
radical-shift-enter = seguir em frente, para o outro lado
radical-next = próximo
radical-previous = anterior
radical-find = buscar
radical-bring-back = trazer de volta
radical-replace = substituir
radical-close = fechar
radical-open = abrir
radical-save = salvar
radical-scratchpad = scratchpad
radical-into-scratchpad = para dentro do scratchpad
radical-new = novo
radical-end = apagar de vez
radical-buffer = buffer
radical-this = este
radical-go = ir para
radical-command = comando
radical-split = dividir
radical-list = lista
radical-windows = janelas
radical-time = um ponto no tempo
radical-selections = seleções
radical-not = não: o contrário da ação depois dele
radical-not-this = não esta: as outras
radical-command-line = a linha de comando
radical-evaluate = avaliar (a vírgula, como na quasiquote do Lisp)
radical-ask = perguntar
radical-equal = igual
radical-more = mais
radical-less = menos
radical-screen-down = uma tela para baixo
radical-screen-up = uma tela para cima
radical-erase-before = apagar o caractere anterior
radical-erase-after = apagar o caractere seguinte
radical-with-shift = { $meaning }, ao extremo
radical-with-alt = { $meaning } (Alt: de qualquer modo)
radical-with-ctrl = { $meaning } (Ctrl: o próprio editor)
radical-verb = { $meaning } (verbo)
radical-unit = { $meaning } (unidade)

# Help (docs/keys.md §5.16). An effect completes "effect: ...": what the
# command touches, as declared in crates/ae/src/command_effects.rs.
explain-nothing = nada
explain-effect = efeito: { $effect }
help-not-available = As teclas em uso não têm manual.
effect-pure = não muda texto nem arquivo
effect-read-file = lê arquivos
effect-write-buffer = muda o texto, não o arquivo
effect-write-history = grava no histórico do projeto
effect-write-file = grava arquivos
effect-shell = roda outro programa
effect-network = usa a rede
# How the Delete key is called in a message.
key-delete = Delete

## As listas (crates/zigen/SPEC.md §5.15).
list-filter = digite para filtrar
# In a list's title bar, while a filter hides some of its items.
list-count-filtered = { $shown } de { $total }
list-key-run = executar
list-key-explain = explicar
list-key-open = abrir
list-key-go = ir
list-key-review = revisar
list-key-move = mover
list-key-name = nome
list-key-complete = completar
list-key-history = histórico
list-key-close-buffer = fechar buffer
list-key-scroll = rolar
list-key-close = fechar
list-key-compare = comparar com agora
list-key-restore = restaurar
## Ao lado de um checkpoint em "* h".
review-preview-nothing = nada mudou desde então
review-preview-more = { $count ->
    [one] mais um arquivo
   *[other] mais { $count } arquivos
}
review-preview-hunk = { $file } · trecho { $number } de { $of }

# Notifications (docs/decisions/0026-placement-notifications-scratchpad.md
# §3). Under the last one, when more don't fit; $key opens the messages.
notice-more = +{ $count } mais · { $key }
notice-none = Nenhuma notificação para dispensar.
# do-not-disturb (alias dnd); $key opens the messages.
notice-quiet-on = Não perturbe ligado. As mensagens vão para { $key }.
notice-quiet-for = Não perturbe por { $time }. As mensagens vão para { $key }.
notice-quiet-off = Não perturbe desligado.
invalid-duration = Não é um tempo: "{ $typed }". Digite como 30m, 90s ou 1h30m.
# An agent's turn, as its hooks tell (app/agents.rs). The two parts of
# "4 files changed, 6 hunks".
agent-files-changed = { $count ->
    [one] 1 arquivo alterado
   *[other] { $count } arquivos alterados
}
agent-hunks = { $count ->
    [one] 1 trecho
   *[other] { $count } trechos
}
agent-finished = terminou
agent-hunks-to-review = { $count ->
    [one] 1 trecho para revisar
   *[other] { $count } trechos para revisar
}
# Pede permissão, e o hook pode dizer para qual ferramenta.
agent-asks = pede permissão
agent-asks-to-run = pede permissão para rodar { $tool }
agent-waiting = está esperando você
agent-answer-there = responda no terminal dele
agent-answer-there-short = no terminal dele
agent-terminal-unknown = o ae não sabe onde está o terminal desse agente.
agent-none-waits = Nenhum agente espera por você.
agent-stopped-on-error = parou: { $error }
# Someone other than you interrupted it: a session of the agent, or a
# hook (also a plugin, a permission check or a service).
agent-stopped-by = foi parado por { $who }
agent-stopped-by-session = outra sessão
agent-stopped-by-hook = um hook
hooks-newer-events = o ae pode saber quando o claude-code começa, termina, para ou espera você: rode ae hooks install
# The kinds of error Claude Code tells (StopFailure's "error").
agent-error-rate-limit = limite de uso
agent-error-authentication-failed = falha na autenticação
agent-error-oauth-org-not-allowed = organização não permitida
agent-error-account-on-hold = conta suspensa
agent-error-billing-error = erro de cobrança
agent-error-invalid-request = pedido inválido
agent-error-model-not-found = modelo não encontrado
agent-error-server-error = erro no servidor
agent-error-max-output-tokens = limite de saída atingido
agent-error-cloud-credential-error = erro na credencial da nuvem
agent-error-unknown = erro desconhecido

# A tela de config, >config — mesmas chaves do bloco de en.ftl.
config-group-editor = editor
config-group-screen = tela
config-group-agents = agentes e avisos
config-group-keyboard = teclado
config-label-tab-width = largura do tab
config-label-indent-with-spaces = espaços no lugar do tab
config-label-wrap = quebra de linha
config-label-line-numbers = números de linha
config-label-syntax = cores da sintaxe
config-label-theme = tema
config-label-dim-inactive-windows = apagar janelas inativas
config-label-modeline-arrow = seta na modeline
config-label-spinner = spinner do agente
config-label-start-screen = tela inicial ao abrir
config-label-scratch-at-start = *scratch* ao abrir
config-label-scratchpad-width = largura do scratchpad
config-label-scratchpad-height = altura do scratchpad
config-label-record-prompts = guardar os pedidos
config-label-desktop-notifications = avisos no desktop
config-label-notification-seconds = tempo do aviso
config-label-notification-allow = passam no não perturbe
config-label-keyboard-layout = layout do teclado
config-label-language = idioma
config-about-keyboard-layout-qwerty = como as teclas estão impressas
config-about-keyboard-layout-qwerty-abnt = atalhos pela posição no ABNT2
config-about-wrap-auto = em Markdown e arquivos de texto
config-about-wrap-on = em todo arquivo
config-about-wrap-off = em nenhum
config-about-desktop-notifications-auto = no Kitty
config-about-desktop-notifications-on = em todo terminal
config-about-desktop-notifications-off = nunca
config-about-modeline-arrow-auto = no Kitty
config-about-modeline-arrow-on = a fonte precisa ter
config-about-modeline-arrow-off = blocos retos
config-about-language-en = English
config-about-language-pt-br = português do Brasil
config-value-yes = sim
config-value-no = não
config-value-none = ninguém
config-value-system = o do sistema
config-current-value = atual
config-from-you = seu :{ $line }
config-from-project = projeto :{ $line }
config-problem-note = o ae segue com a última config que funcionou; nada é gravado até corrigir
config-no-file = Não há config.toml onde gravar: o ae está sem configuração.
config-file-has-changes = { $file } tem alterações não salvas: salve ou recarregue primeiro.
config-undo-file-changed = config.toml foi editado depois; desfaça por lá.
config-undone = de volta a { $name } = { $value }
config-by-screen-now = pela tela · agora
config-by-screen = pela tela · { $ago }
config-project-file = deste projeto
config-project-wins = { $count ->
    [one] o projeto vence nesta
    [2] o projeto vence nestas duas
   *[other] o projeto vence nestas { $count }
}
echo-open-line = abre a linha { $line }
echo-open-file = abre o arquivo
list-key-choose = escolher
list-key-write = gravar
list-key-mark = marcar
