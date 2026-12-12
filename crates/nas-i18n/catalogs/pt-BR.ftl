# pt-BR catalog — docs/decisions/0016-i18n.md. Every key here also
# exists in en.ftl (the reference catalog); a key missing here falls
# back to English at runtime (`Catalog::get`). The messages below
# stay in Portuguese — only this header comment is English.

window-split-review-refused = Não é possível dividir a janela de revisão.
window-close-only-window = Só há uma janela — nada para fechar.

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
command-desc-start-selection = marcar seleção
command-desc-select-all = selecionar tudo
command-desc-paste = colar
command-desc-repeat = repetir o último comando que alterou o texto
command-desc-search = buscar
command-desc-goto-line = ir para uma linha
command-desc-enter-insert = entrar no modo de inserção
command-desc-enter-visual = entrar no modo visual
command-desc-enter-sequential = modo sequencial
command-desc-open-command-palette = paleta de comandos
command-desc-open-command-line = linha de comando
command-desc-delete = apagar
command-desc-copy = copiar
command-desc-cut = recortar
command-desc-word = palavra
command-desc-paragraph = parágrafo
command-desc-go = ir para
command-desc-leader = líder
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
command-desc-switch-buffer = trocar de buffer
command-desc-close-buffer = fechar o buffer atual
command-desc-reload-buffer = recarregar o buffer a partir do disco
command-desc-tempo = tempo (checkpoints e histórico)
command-desc-checkpoint-new = novo checkpoint
command-desc-checkpoint-list = listar checkpoints
command-desc-checkpoint-diff = diff entre checkpoints
command-desc-checkpoint-restore = restaurar checkpoint
command-desc-checkpoint-blame = autoria (histórico do arquivo)
command-desc-history-delete = apagar histórico do projeto
command-desc-message-history = histórico de mensagens
command-desc-review-open = revisar a sessão de IA mais recente
command-desc-review-open-picker = revisar — escolher o checkpoint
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
command-desc-janela = janela (dividir, fechar, redimensionar)
command-desc-split-right = dividir ao lado
command-desc-split-below = dividir embaixo
command-desc-close-window = fechar esta janela
command-desc-only-window = manter só esta janela
command-desc-equalize-windows = igualar os tamanhos das janelas
command-desc-grow-window = aumentar esta janela
command-desc-shrink-window = diminuir esta janela
command-desc-focus-window-left = ir para a janela à esquerda
command-desc-focus-window-right = ir para a janela à direita
command-desc-focus-window-down = ir para a janela abaixo
command-desc-focus-window-up = ir para a janela acima

# nas-keys::KeymapError — same keys as en.ftl's own block; see that
# file's comment for what they're for.
keymap-error-toml = keymap malformado: { $details }
keymap-error-invalid-key = tecla inválida no keymap: { $key }
keymap-error-unknown-action = ação desconhecida no keymap: { $name }
keymap-error-unknown-object = objeto desconhecido no keymap: { $name }
keymap-error-unknown-command = [aliases] aponta pra um comando que não existe: { $name }
keymap-error-alias-shadows-command = [aliases] não pode usar { $name }: já é o nome de um comando existente

# nas_config::ConfigErrorKind — same keys as en.ftl's own block; see
# that file's comment for what they're for.
config-error-invalid-toml = TOML inválido: { $details }
config-error-unknown-key = chave desconhecida: { $key }
config-error-project-only-option = a opção { $key } só vale na configuração do usuário, não no projeto
config-error-read-failed = não foi possível ler: { $details }
config-error-internal-merge-error = erro interno ao combinar o keymap: { $details }
config-error-commands-table-leftover = [commands] não é mais lido daqui — descrições de comando agora vêm de ~/.config/nas/i18n/<idioma>.ftl (docs/decisions/0016-i18n.md)
config-error-renamed-action = nome antigo { $old }, use { $new }
config-error-expected-table-at-root = esperava uma tabela na raiz
config-error-unknown-theme-scope = escopo de tema desconhecido: { $scope } (veja docs/decisions/0010-destaque-de-sintaxe.md)
config-error-expected-style-table = { $scope }: esperava uma tabela de estilo (fg/bold/italic/underline)
config-error-unknown-style-field = { $scope }.{ $field }: campo de estilo desconhecido (use fg, bold, italic ou underline)
config-error-expected-color-text = { $scope }.fg: esperava um texto
config-error-expected-style-bool = { $scope }.{ $field }: esperava um booleano
config-error-invalid-hex-color = { $scope }.fg: esperava uma cor no formato "#RRGGBB", recebeu { $value }
config-error-reserved-color = o escopo { $scope } do tema usa uma cor reservada pra estado (#{ $hex }) — ver docs/decisions/0010-destaque-de-sintaxe.md §4
config-error-suggestion = (você quis dizer { $name }?)

# nas_config::OptionProblem — mesmas chaves do bloco de en.ftl.
config-error-expected-bool = { $key }: esperava um booleano (true ou false)
config-error-expected-int = { $key }: esperava um número inteiro
config-error-int-out-of-range = { $key }: esperava um número entre { $min } e { $max }, recebeu { $value }
config-error-expected-string = { $key }: esperava um texto
config-error-unknown-keyboard-layout = { $key }: layout de teclado desconhecido { $value } — use "qwerty" ou "qwerty-abnt"
config-error-unknown-wrap-value = { $key }: valor desconhecido { $value } — use "auto", "on" ou "off"
config-error-unknown-language = { $key }: idioma desconhecido { $value } — use { $supported }
