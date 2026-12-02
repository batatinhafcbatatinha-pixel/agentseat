# agentseat

[English](../README.md) | **Português (Brasil)**

Um assento para a IA no seu PC: ela usa **uma janela** enquanto você usa o resto.

Monitor ultrawide, a IA abre um jogo no canto esquerdo e confere os gráficos; você assiste a um vídeo no canto
direito. Ela não mexe no seu cursor, no seu teclado nem no seu foco. Se você clicar na janela dela, ela pausa na
hora e retoma sozinha alguns segundos depois que você parar.

Servidor [MCP](https://modelcontextprotocol.io) em Rust para Windows 10/11 (x64). Funciona com Claude Code, Codex
e qualquer cliente MCP.

> [!WARNING]
> **Não use o agentseat em jogos online.** Para jogar, ele injeta uma DLL no processo do jogo e muda como o jogo lê
> os comandos. Sistemas anti-cheat e as regras do jogo podem ver isso como trapaça, e **sua conta pode ser
> banida**. Por padrão o agentseat recusa jogos com anti-cheat conhecido (EasyAntiCheat, BattlEye, Vanguard e outros), mas a
> lista não é completa e um jogo online pode banir mesmo sem anti-cheat. Use só em jogos offline, por sua conta e
> risco.

## Estado

**M1 (núcleo) pronto:** achar janelas pelo nome, pegar uma como assento, ver em tempo real (captura contínua,
espera por mudança, clipe dos últimos segundos), borda configurável, aviso quando você assume a janela, parada geral.
**M2 (apps comuns) pronto:** a IA lê os controles da janela (árvore de acessibilidade) e aperta, preenche, marca e
rola cada um, além de clicar, digitar e apertar teclas, tudo em segundo plano: seu cursor, seu teclado e a janela da
frente continuam seus.
**M3 (jogos) pronto:** a IA abre um jogo numa parte do monitor (metade esquerda por padrão) e joga com teclado,
mouse e controle de Xbox próprios, injetados no jogo, enquanto você fica com os seus e usa o resto do PC. Testado
com três jogos de console recompilados (Xbox 360, PSP e Xbox): menus, telas de título e uma luta.

## Instalar

```
cargo install --path .
```

Claude Code:

```
claude mcp add agentseat -- agentseat mcp
```

Codex (`~/.codex/config.toml`):

```toml
[mcp_servers.agentseat]
command = "agentseat"
args = ["mcp"]
```

O cliente abre `agentseat mcp`, uma ponte leve; ela liga o servidor único do PC (`agentseat serve`) se ele não
estiver rodando. Vários clientes ao mesmo tempo usam o mesmo servidor. Ele se desliga sozinho depois de 10 min
sem nenhum cliente.

## Ferramentas

| Ferramenta | O que faz |
| --- | --- |
| `windows {query?}` | Lista janelas (título, processo, monitor, posição); `query` filtra por palavras, sem acento |
| `take {hwnd, game?}` | Pega a janela como assento: começa a captura contínua e mostra a borda. `game: true` dá a um jogo aberto a entrada própria da IA |
| `release {seat}` / `seats` | Devolve um assento / lista os desta sessão e o estado |
| `frame {seat, region?, max_px?, quality?}` | O quadro mais recente, sem espera (JPEG, lado maior 1280 por padrão) |
| `wait_change {seat, region?, threshold?, timeout_ms?}` | Espera a imagem mudar; volta antes se você assumir a janela |
| `clip {seat, seconds?, frames?}` | Alguns quadros-chave dos últimos segundos |
| `events` | Avisos pendentes (eles também vêm junto de toda resposta, em `AVISOS`) |
| `style {color?, level?, grace_ms?}` | Cor e nível da borda, tempo até retomar depois de você; fica salvo |
| `ui_tree {seat, max_nodes?}` | Os controles da janela, numerados: tipo, nome, valor, posição, ações aceitas |
| `ui_act {seat, element, action, value?}` | `invoke`, `set_value`, `toggle`, `expand`, `collapse`, `select`, `scroll_up`, `scroll_down` |
| `click {seat, x, y, button?, double?}` | Clica num ponto do quadro, por mensagem à janela: seu cursor não se move |
| `type {seat, text, element?}` | Digita no controle com foco (ou num elemento do `ui_tree`) |
| `key {seat, keys, element?}` | Teclas e acordes: `"enter"`, `"ctrl+a backspace"`, `"shift+tab"` |
| `launch {exe, args?, cwd?, env?, area?, game?}` | Abre um programa em segundo plano (nunca na frente), posiciona (metade `left` por padrão) e pega; em jogos, injeta a entrada da IA |
| `place {seat, area}` | Move e redimensiona a janela sem ativá-la: `left`, `right`, `top`, `bottom`, `full` ou `{x,y,w,h}` |
| `press {seat, keys, ms?}` | Teclas no jogo: cada acorde segurado `ms` (padrão 80) e solto |
| `key_down` / `key_up {seat, key}` | Segura / solta uma tecla no jogo (andar, acelerar) |
| `mouse {seat, action, x?, y?, dx?, dy?, button?}` | Mouse próprio do jogo: ir a um ponto ou mover por deltas (mirar), down, up, click |
| `pad {seat, buttons?, lx?, ly?, rx?, ry?, lt?, rt?, ms?}` | Controle de Xbox próprio do jogo: botões, sticks (-1..1), gatilhos (0..1) |
| `release_all {seat}` | Solta todas as teclas, botões e sticks |

**Borda:** desenhada em volta da janela; quando a janela ocupa uma borda ou metade da tela, por dentro da beirada dela.  `off`, `sutil` (2 px), `normal` (4 px, padrão), `forte` (6 px, pisca ao agir). Cor `#RRGGBB` ou
`laranja` (padrão), `vermelho`, `verde`, `azul`, `roxo`, `amarelo`, `branco`, `ciano`, `rosa` (os nomes em inglês
também valem: `subtle`, `strong`, `orange`, `blue`...). Peça à IA
("deixa a borda azul e sutil") ou edite `%APPDATA%\agentseat\config.json`.

**Você assume:** clicar ou digitar na janela da IA pausa as ações dela ali; depois de `grace_ms` (padrão 3000) sem
você mexer, ela retoma e é avisada. O agentseat só **observa** seu mouse e teclado; nunca bloqueia nem injeta nada.

**A janela da frente continua sua:** enquanto uma ação da IA roda, a janela dela não pode ser ativada; um controle
clicado nunca a traz para frente nem cancela o que você está fazendo (um arrasto, um menu). Alguns apps leem o teclado
real para atalhos (`ctrl+s`); nesses a IA usa `ui_act` no menu ou botão, ou pega a janela com `game: true` (Chrome,
VS Code e outros apps Electron ignoram teclas quando não estão na frente, e funcionam assim; dê ao Chrome da IA um `--user-data-dir` próprio, para ser
um navegador só dela, separado do seu).

**Jogos:** o agentseat injeta uma DLL pequena no jogo. Enquanto a IA joga, o jogo se acha em foco e lê as teclas,
o mouse e o controle da IA (estado das teclas, entrada bruta, XInput, inclusive quando carregado pelo SDL), nunca os
seus. Seu cursor nunca é movido nem preso. Quando você clica no jogo, ele é seu na hora: a DLL sai do caminho e o
jogo lê a sua entrada real; quando você sai, a IA retoma. Só jogos de 64 bits. Veja o aviso no topo.

**Jogos com anti-cheat** são recusados por padrão. Só você pode liberar, por sua conta e risco, acrescentando
`"allow_anticheat": true` em `%APPDATA%\agentseat\config.json`: nenhuma ferramenta muda essa opção, então a IA não
consegue ligá-la. Com ela ligada, o agentseat entra no jogo mesmo assim e mostra **para você** uma caixa de aviso com o
anti-cheat encontrado. A maioria dos anti-cheats bloqueia ou detecta a injeção: espere o jogo fechar e uma conta online
ser banida.

**Parada geral:** `Ctrl+Alt+Pause` pausa tudo; de novo, desfaz.

## Roteiro

1. **Núcleo** (pronto).
2. **Apps comuns** (pronto): clicar, digitar e ler a árvore de acessibilidade, em segundo plano.
3. **Jogos** (pronto): DLL injetada que dá ao jogo um teclado, mouse e controle próprios e faz ele se achar em foco
   (recusa processos com anti-cheat).
4. OCR local e reflexos (segurar uma tecla até algo aparecer na tela, sequências com tempo exato).
5. Navegador próprio da IA pelo Chrome DevTools Protocol.
6. Extras: cursor-fantasma, gravação da sessão, vários agentes com assentos próprios.

## Desenvolvimento

```
cargo test                                   # testes que não precisam da área de trabalho
cargo test -- --include-ignored --skip manual   # todos, numa sessão Windows com área de trabalho
cargo test --test userinput -- --ignored manual  # precisa de uma pessoa clicando
```

Design e plano: [`superpowers/specs/`](superpowers/specs/) e [`superpowers/plans/`](superpowers/plans/).

## Relacionados

Faz parte das nossas ferramentas de IA: [ai-tools](https://github.com/batatinhafcbatatinha-pixel/ai-tools) (a equipe
de agentes `team.py`, skills e um índice das ferramentas que usamos).

## Referências e agradecimentos

Código próprio (licença MIT). Estudados como referência, sem código copiado:
[open-computer-use](https://github.com/iFurySt/open-computer-use) (MIT, computer use não intrusivo pela
acessibilidade), [ProtoInput](https://github.com/Ilyaki/ProtoInput) (MIT, entrada separada por janela em jogos),
[Nucleus Co-op](https://github.com/SplitScreen-Me/splitscreenme-nucleus) (só ideias) e
[Win32CaptureSample](https://github.com/robmikh/Win32CaptureSample) (Windows Graphics Capture).
