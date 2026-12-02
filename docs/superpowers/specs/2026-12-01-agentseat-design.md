# agentseat: design

Data: 2026-12-01. Status: rascunho para aprovação.

## Intenção

Dar à IA (Claude Code, Codex, qualquer cliente MCP) um "assento" próprio no PC do usuário: ela usa uma janela
(um jogo, um Chrome, um app) **ao mesmo tempo** em que o usuário usa o resto do computador, sem nunca tomar o
cursor, o teclado ou o foco dele.

Cena-guia do usuário: monitor ultrawide; a IA abre um jogo no canto esquerdo para conferir os gráficos e o controla;
o usuário assiste YouTube e pesquisa no canto direito. Nenhum dos dois atrapalha o outro.

Por quê: hoje as ferramentas de computer use (ex. domdomegg/computer-use-mcp) tiram print da tela inteira e mexem
no mouse e no teclado de verdade; enquanto a IA trabalha o PC fica inutilizável, e qualquer toque do usuário faz a
IA errar. Também são lentas (print a cada passo; open-computer-use abre um PowerShell por ação no Windows).

## Objetivos

- Servidor MCP (stdio) em Rust, um processo residente; uma ação custa milissegundos, não o tempo de abrir um shell.
- Windows 10/11 x64 (a máquina do usuário: Windows 11 Home, GPU NVIDIA).
- Três faixas, todas por janela e em segundo plano:
  1. **Apps**: UI Automation (árvore de acessibilidade, Invoke/Value/Toggle/Scroll patterns), com mensagens de
     janela (PostMessage de teclas, texto e cliques) como alternativa. Nada de SendInput.
  2. **Navegador**: um Chrome/Edge próprio da IA (perfil separado, nunca o perfil do usuário) controlado pelo
     Chrome DevTools Protocol: abrir, navegar, clicar, digitar, ler a página, print da aba.
  3. **Jogos**: a IA abre o jogo pelo agentseat, que injeta `agentseat_hook.dll`. A DLL faz o jogo acreditar que
     está em foco e lhe entrega um teclado, um mouse e um controle virtuais, alimentados pelo servidor. O cursor e o
     teclado reais continuam do usuário.
- **Captura contínua**: Windows Graphics Capture por janela (funciona com a janela coberta por outras), 30–60 qps
  num buffer circular na memória. A IA não espera print: pega o quadro de agora.
- **Ver sem gastar**: ferramentas que só devolvem imagem quando importa: quadro atual (recorte e escala), "espere
  até mudar" (região, tempo limite), clipe (N quadros-chave dos últimos S segundos), "espere até aparecer o texto"
  (OCR local do Windows, `Windows.Media.Ocr`, grátis).
- **Reflexos**: ações com condição executadas pelo servidor, no tempo do jogo e não no tempo do modelo: segurar
  tecla até X (texto aparece, região muda/para de mudar, tempo), sequências com tempo exato (macro), soltar tudo
  ao terminar.
- **Visível sem exagero** (decisão do usuário): só uma borda simples em volta da janela da IA enquanto ela age,
  nada de tela escurecida ou painéis. Cor e nível de destaque configuráveis pelo usuário, também pedindo à IA
  (`style {color, level}`); níveis: `off`, `sutil` (borda fina), `normal`, `forte` (borda grossa, pulsa ao agir).
- **Usuário assume na hora** (decisão do usuário): se o usuário clica ou digita na janela da IA, o input real dele
  chega ao programa normalmente, a IA recebe um aviso imediato e seus comandos naquela janela ficam pausados
  (recusados com "usuário no controle"). Depois de alguns segundos sem input do usuário naquela janela (padrão 3 s,
  configurável) a IA retoma e é avisada. Motivo: a IA parada num menu, o usuário clica rápido para adiantar.
- **Parada geral**: um atalho global (Ctrl+Alt+Pause) para tudo e solta todas as teclas/botões virtuais.

## Fora do escopo (agora)

- macOS e Linux.
- Máquina virtual ou segunda sessão do Windows (Home não tem Hyper-V nem sessão remota).
- Jogos online com anti-cheat.
- Substituir o Claude in Chrome no navegador do próprio usuário.

## Anti-objetivos (seria fracasso mesmo funcionando)

- Mexer no cursor, no teclado ou no foco do usuário sem ele pedir.
- Causar ban: a DLL **recusa** processos com anti-cheat conhecido (EasyAntiCheat, BattlEye, Vanguard, Ricochet,
  PunkBuster: módulos carregados, serviços, arquivos do jogo) e avisa por quê.
- Tocar no perfil do Chrome do usuário, nas senhas ou nos cookies dele.
- Agir sem mostrar: toda janela em que a IA age tem a borda (exceto se o usuário pôs o nível `off`).

## Restrições

- Direitos: código nosso, licença MIT. open-computer-use (MIT) e ProtoInput (MIT) são referência; se algum trecho
  for adaptado, o aviso de copyright vai para `THIRD_PARTY_NOTICES.md`. Nucleus Co-op é GPL-3: só ideias, nada de
  código. Dependências só com licença permissiva (MIT, Apache-2.0, BSD, Zlib), conferidas por `cargo deny`.
- Nada de dados pessoais no repo.

## Abordagens consideradas

1. **Fork do open-computer-use** trocando a parte Windows por Rust. Mantém MCP e skill prontos, mas a parte
   Windows é Go + um script PowerShell de 2.200 linhas executado por ação (lento), o projeto muda todo dia
   (conflitos), e a faixa de jogo não existe lá.
2. **Fork do computer-use-mcp**: simples, mas é exatamente print da tela inteira + mouse real; sobraria pouco.
3. **Repo novo em Rust** (escolhido pelo usuário): rápido, desenho nosso, três faixas com o mesmo jeito de ver e
   agir por janela. Custo: começa do zero e é só Windows.

## Arquitetura

```
cliente MCP (Claude Code, Codex...)
      │ stdio JSON-RPC
agentseat.exe  (servidor residente)
 ├─ seats: cada janela/processo que a IA pode usar (abertos por ela ou liberados pelo usuário)
 ├─ capture: WGC por janela → buffer circular de quadros (GPU→CPU só quando alguém pede)
 ├─ lanes: apps (UIA + PostMessage) | browser (CDP) | game (IPC com a DLL)
 ├─ reflexes: condições sobre os quadros/OCR + ações temporizadas
 └─ overlay: moldura em volta da janela ativa da IA; atalho global de parada
      │ memória compartilhada (estado de teclas, mouse virtual, controle) + eventos
agentseat_hook.dll  (dentro do jogo)
   ganchos: GetForegroundWindow/GetActiveWindow/GetFocus, mensagens de ativação,
   GetAsyncKeyState/GetKeyState/GetKeyboardState, GetCursorPos/SetCursorPos/ClipCursor,
   GetRawInputData/GetRawInputBuffer, XInputGetState; DirectInput8 depois
```

Crates previstas (a confirmar licença): `windows` (Win32/WinRT), `rmcp` (SDK MCP oficial em Rust) ou JSON-RPC
próprio, `retour` ou `minhook` (ganchos), `tokio`, `image`/codificador JPEG, `tungstenite` (CDP).

## Ferramentas MCP (primeira versão)

- `windows {query?}`: janelas abertas com título, processo, monitor e posição, para a IA achar a certa pelo nome
  e pelo contexto da conversa (decisão do usuário: a IA escolhe a janela sozinha, sem diálogo de liberação).
- `seats_list`, `take {janela}` (vira assento da IA), `launch {exe|url, args, lane}`, `release`, `close`,
  `style {color, level}`.
- `frame {seat, region?, max_px?}`, `wait_change {seat, region?, timeout}`, `clip {seat, seconds, frames}`,
  `wait_text {seat, text, timeout}`, `ocr {seat, region?}`.
- Apps: `ui_tree {seat}`, `ui_act {seat, element, action, value?}`, `key`, `type`, `click {x,y}` (por mensagem).
- Navegador: `goto`, `click {selector|x,y}`, `type`, `read {selector?}`, `eval`.
- Jogo: `key_down/up`, `press {key, ms}`, `mouse_move {dx,dy|x,y}`, `mouse_button`, `pad {sticks, triggers,
  buttons}`, `release_all`.
- Reflexos: `hold {input, until:{text|change|stable|ms}}`, `sequence [{input, at_ms}]`.

## Marcos

1. Núcleo: servidor MCP, seats, `windows`/`take`, captura WGC contínua, `frame`/`wait_change`/`clip`, borda,
   aviso de usuário no controle e atalho de parada.
2. Faixa de apps (UIA + mensagens).
3. Faixa de jogo: DLL + injeção ao abrir o processo + recusa por anti-cheat; testada primeiro num **jogo de teste
   nosso** (app Win32/D3D11 pequeno que lê Raw Input e XInput e desenha o que recebe). Jogo real: fica para
   outro momento (decisão do usuário). Só 64 bits por enquanto.
4. OCR e reflexos.
5. Faixa de navegador (CDP).
6. Extras: cursor-fantasma desenhado na janela da IA; gravação da sessão em vídeo para revisar; aparecer no
   escritório do team.py; vários agentes, cada um com o seu assento.

## Decisões tomadas pelo Claude (o usuário pode corrigir)

- **Um servidor por PC**: `agentseat` roda em segundo plano (um só); cada cliente MCP abre `agentseat mcp`, uma
  ponte stdio fina que fala com ele por named pipe. Assim dois agentes não disputam atalho, borda e memória da DLL.
- **Abrir sem roubar foco**: processos abertos com `SW_SHOWNOACTIVATE`; dentro do jogo a DLL neutraliza
  `SetForegroundWindow`/`SetActiveWindow`/`BringWindowToTop`. Chrome: melhor esforço (pode piscar ao abrir).
- **Como o input real do usuário é percebido**: na faixa de jogo pela própria DLL (input real chegando à janela);
  nas outras por hook de baixo nível de mouse/teclado (`WH_MOUSE_LL`/`WH_KEYBOARD_LL`, só observa, nunca bloqueia)
  com a janela sob o cursor / em foco sendo um assento.

## Deixado para quem construir

Formato exato do IPC, nomes internos, codificação das imagens (JPEG com qualidade ajustável é o ponto de partida),
estratégia de testes por marco (testes unitários + o jogo de teste + execução real no PC).
