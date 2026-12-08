# Plano para 08/12: o gargalo das mesh shaders emuladas na RX 5700 XT

Escrito na madrugada de 08/12/2026 (hora do PC, UTC-4), depois dos testes play24 a play30.
Tudo o que está abaixo foi medido com `LARP_CARD_TIMES=1` e o medidor de uso de CPU e GPU
(`target\rx-scratch\tools\usage-sampler.ps1`), na rua, com FSR equilibrado (1120x624) e a geração
de quadros desligada.

## Resultado de 08/12 (tarde): play31 a play33

| Teste | Mudança | Rua pesada |
|---|---|---|
| play30 | Ponto de partida | 12,0 fps (83 ms), placa 79,5 ms |
| play31 | Barreiras modernas com estágio certo (`LARP_MESH_RECORDS_SYNC`, `1af20ca3`) | 13,5 fps (74 ms), placa 70 ms; desenho por pedaço 6,0 → 4,1 µs |
| play32 | Buffer das mesh shaders em 128 MB (padrão agora, `cf310062`) | placa 70 → 59 ms; pedaços por draw indireto 1,36 → 1,00 |
| play32 | `lod_scale` 0.5 no F10 (o valor agora fica, port de larpcity #1937, `de71f305`) | mesmo ponto parado: 14,8 → 18 a 20 fps |
| play33 | `LARP_PIPELINE_HOLD=all`: compilar a fila de ~23.600 pipelines no menu | (libera as 2 threads de fundo) |

- O item 1 do plano abaixo caiu: o jogo pede até **2.835 grupos** num registro indireto (play31),
  então `LARP_MESH_RECORDS_GROUPS` fica em 4096.
- Com `lod_scale` 0.5 a GPU continua em 98%, mas a CPU sobe pra 84% (núcleo mais ocupado 89%):
  a CPU é o próximo limite, por isso a fila de pipelines.
- Ainda são uns 2.700 pedaços de desenho por quadro na rua, a uns 5 µs cada. Juntar pedaços
  (item 3) continua sendo o maior ganho possível do lado da GPU.

## Resultado de 08/12 (noite): play34 a play40

| Teste | Mudança | Resultado |
|---|---|---|
| play34 | Draws indiretos de mesh em lote (`LARP_MESH_RECORDS_BATCH`, 32, `c8237a76`) | mesh shaders na rua ~21 → ~15 ms; placa 63-66 → 46-54 ms; **agora o limite é a CPU** (88%) |
| play35/36 | Medição de CPU por thread | o jogo usa ~5,7 dos 8 processadores lógicos; o app do Claude ~0,4 |
| play37 | `LARP_RECORD_TIMES=1` | as threads do jogo passam ~160 ms de CPU por quadro dentro dos comandos do layer (28.500 comandos, 5,6 µs cada) |
| play38 | Por tipo de comando | draws indiretos ~75 ms (4.060, 19 µs cada), dispatches ~25 ms; com binóculo/tiro: 43.500 comandos, 190-250 ms |
| play39 | Partes do bind | binds 86 ms (8.354, 10,5 µs): tabelas e listas 44,5 ms (4,1 µs por estágio), views de raiz 20 ms |
| play40 | Amostrador externo (`tools/rip-sampler.ps1`) | trabalho real (sem esperas): jogo ~37%, layer gráfico ~18%, driver AMD + D3D12 ~10%, áudio ~8%, arquivos/descompressão ~5%, memcpy/alocador ~7% |

- O custo do layer está **espalhado**: não há uma função que sozinha pese mais que ~1,5% do
  trabalho. O maior grupo é a montagem das tabelas de descritores (`stage_lists`, `list_entry`,
  `descriptor::stage::{quick,take,take_entry,staged_record}`, `shape_number`), ~2-3% do trabalho.
- `NtReadFile` aparece com 16% das amostras "de trabalho", mas são threads paradas em leitura de
  arquivo (streaming), não CPU.
- O amostrador: `tools/rip-sampler.ps1 -Out <arq> -Seconds 60 -Hz 100` com o jogo aberto; nomeia as
  funções do `larp.exe` pelo `larp.pdb` e as do Windows e do driver pelas exportações (aproximado).

## Onde estávamos de manhã

O jogo fica entre 10 e 12 fps na rua e entre 21 e 27 fps em lugar fechado. Na rua, a placa
fica ocupada de 78 a 100 ms por quadro (99% de uso de GPU no play30), e a CPU fica em 69%. O
limite é a GPU.

### O que cada teste mostrou

| Teste | Mudança | Resultado na rua |
|---|---|---|
| play23 | Heap gráfico escrito direto na VRAM (Resizable BAR) | CPU por quadro caiu pela metade (7,8 → 3,8 ms); fps igual |
| play24 | Primeira medição | GPU 90%; mesh shaders emuladas = 60% do tempo listado |
| play25b | Rodízio do buffer das mesh shaders (`LARP_MESH_RECORDS_RING`) | Igual ao play24 |
| play27 | FSR ultra desempenho (1/3 dos pixels) | Quadro igual (83 ms): **não é pixel** |
| play28 | Medição separando compute e desenho | Desenho 22 ms, compute 15 ms por quadro |
| play29 | Desenho indexado, cada vértice calculado uma vez | **Pior**: desenho 27 ms, compute 17 ms |
| play30 | Indexado desligado de novo + contadores | Igual ao play28 (quadro 82 a 94 ms) |

### O diagnóstico

O custo não está no que cada mesh shader desenha. Está em **quantos pedaços** a placa executa:

- Na rua, cerca de **3.200 a 3.750 pedaços de mesh por quadro**. Cada pedaço é um compute (o
  mesh shader do jogo traduzido), uma barreira, e um desenho (o nosso shader de vértice).
- Cada pedaço custa uns **12 µs** (7 de desenho e 4,5 de compute), quase fixos. Menos pixels
  não mudou, menos vértices não mudou, e mais transições (o indexado) piorou.
- No play30, **90% dos pedaços vêm de draws indiretos** do jogo:
  - cerca de 2.300 execuções indiretas por quadro, **todas com 1 registro só** (`largest_most=1`);
  - cerca de 2.900 pedaços indiretos por quadro: uns 600 são pedaços extras vazios, porque
    cada registro é executado em `ceil(LARP_MESH_RECORDS_GROUPS / per_part)` partes, cheias ou não;
  - cerca de 280 pedaços por quadro vêm de draws diretos.
- A barreira entre o compute e o desenho de cada pedaço é uma barreira UAV do modelo antigo
  (`ResourceBarrier`). Ela não diz qual estágio espera qual, então o driver espera **todo** o
  trabalho anterior acabar, inclusive os desenhos dos pedaços anteriores. A placa esvazia e
  enche de novo milhares de vezes por quadro.

## Plano de amanhã, em ordem

### 1. Teste rápido, sem compilar: menos grupos por registro

`LARP_MESH_RECORDS_GROUPS=1024` (o padrão é 4096). Dois efeitos:

- cada registro indireto passa a ser **1 pedaço**, em vez de até 2 ou 3 (somem ~600 pedaços
  vazios por quadro, uns 19%);
- a região de cada pedaço no rodízio fica pequena, então o rodízio para de dar a volta no
  buffer a cada pedaço (hoje 60 a 70% dos pedaços pagam a barreira antes do compute).

Risco: um registro que peça mais de 1024 grupos perde a geometria além disso. A documentação diz
que o jogo pede "algumas centenas" no máximo, mas a linha que mostra o maior pedido
(`indirect mesh dispatches: the largest group count asked for`, em `host.rs`) é `debug` e não
sai na build de release. **Antes do teste:** passar essa linha para `info` (mudança pequena em
`crates/larp-gpu/src/host.rs`), pra confirmar o maior pedido no mesmo teste.

Ganho esperado: até ~20% menos pedaços, e menos barreiras antes do compute.

### 2. Barreiras modernas com estágio certo (a aposta principal)

O layer já exige e usa as barreiras modernas do D3D12 (`ID3D12GraphicsCommandList7::Barrier`,
`crate::barriers`). Só as barreiras das mesh shaders emuladas (`crate::meshrecords::barrier`,
`uav`) ainda usam o modelo antigo. Trocar por uma barreira de buffer moderna, dizendo exatamente
quem espera quem:

- entre o compute e o desenho de um pedaço: `SyncBefore = COMPUTE_SHADING`,
  `SyncAfter = VERTEX_SHADING`, `AccessBefore = UNORDERED_ACCESS`,
  `AccessAfter = UNORDERED_ACCESS`;
- antes do compute, quando o rodízio dá a volta: `SyncBefore = VERTEX_SHADING`,
  `SyncAfter = COMPUTE_SHADING`.

Assim o driver só espera o compute do pedaço atual, e não os desenhos dos pedaços anteriores. O
desenho N-1 pode continuar enquanto o compute N roda. Não muda shader nenhum, então não tem
retradução. Fica atrás de um interruptor (`LARP_MESH_RECORDS_SYNC=legacy` volta ao atual).
Medir igual: mesmo lugar da rua, `LARP_CARD_TIMES=1`.

Risco: se o driver da AMD tratar as duas formas igual, o ganho é zero. Se a sincronização
estiver errada, aparece geometria piscando ou quebrada (não deve travar, porque é só ordem
de leitura e escrita de um buffer nosso).

### 3. Se o item 2 não bastar: juntar os draws indiretos

As ~2.300 execuções indiretas de 1 registro por quadro são chamadas separadas do jogo, com estado
diferente entre elas. Juntar exige guardar os desenhos e executá-los depois, com o estado de cada
um. É bem mais trabalho e mais risco. Só vale olhar depois de medir os itens 1 e 2.

### 4. Decidir o que fica e enviar

Hoje está tudo **só no PC**, na branch `clancy-port`, sem enviar. O `main` do LumeGX-RDNA1 está
em `3ed407e9`. Commits locais desde então:

- `81579c05`, `2c08d467`, `7e12a69d`, `5e5f65bd`, `9844c0b1`, `cf9610df`, `a2520a2c`: a revisão
  do Old Wolf, `LARP_RT_FINITE` e a máscara de interior (desligada), da outra sessão;
- `5bf4d602`: rodízio das mesh shaders (ligado, não piorou nada);
- `67141909`: medição separada de compute e desenho (só com `LARP_CARD_TIMES`);
- `361899d9`, `b766b3ac`: desenho indexado (desligado por padrão) e contadores de pedaços. O
  tradutor ficou escrevendo a lista de índices: mantê-lo evita outra retradução de 8 minutos.

Proposta: enviar tudo depois do teste do item 1, se não aparecer nada quebrado.

## Pendências que continuam

- **fps cai depois de mudar algo no F10** (upscaler, TAA etc.): ainda em aberto. Não mude o
  modo do FSR com o jogo aberto antes dos testes, pra não misturar as medições.
- **Nativo estoura a VRAM:** no play24 chegou a 8679 MB de um orçamento de 7382 MB. Fique no
  equilibrado ou no desempenho.
- **Fila de pipelines:** depois da retradução do play29 voltou a ter ~40 mil pipelines na fila,
  compilando em segundo plano. Uma sessão com `LARP_PIPELINE_HOLD=all` (parado no menu até
  terminar) libera a CPU depois. A CPU não é o limite agora, então isso pode esperar.
- **Disco C:** 5,4 GB livres. O cache de shaders já passa de 8 GB, porque guarda as traduções
  antigas. Vale limpar as entradas velhas quando sobrar tempo.
- **Geração de quadros:** deixe desligada. Na rua ela custava uns 6 ms por quadro (play24).

## Como repetir uma medição

```powershell
& 'D:\GTA 6\larp-amd\target\rx-scratch\tools\usage-sampler.ps1' -Out 'D:\GTA 6\larp-amd\target\rx-scratch\playNN-usage.csv'
```

E, no Git Bash, em `target\rx-scratch`:

```
LARP_CARD_TIMES=1 bash run-play-noinput.sh playNN
```

Scripts de leitura, em `target\rx-scratch\tools`: `cardtimes.py` (placa ocupada por janela),
`split.py` (compute e desenho das mesh shaders separados; o último argumento é `all-names.txt`),
`cats.py` (por tipo de trabalho), `fpsdump.py` (linhas de fps). Rode-os sobre o log sem as cores
(`sed 's/\x1b\[[0-9;]*m//g' playNN.log > playNN.clean.txt`).
