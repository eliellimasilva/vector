# Arquitetura e roteiro até a v1.0.0

Documento de estudo que consolida como o `vector` deve ser implementado para
chegar a uma v1.0.0 sólida. Baseado em Potrace (Selinger), VTracer
(visioncortex), `image`/`imageproc`/`kurbo` do ecossistema Rust e na
arquitetura pública atual do VTracer.

> **Decisão central:** construir o **core próprio** do `vector` (pipeline em
> estágios sobre IRs próprias), reutilizando apenas peças maduras e
> permissivas do ecossistema (`image` para decodificação; ponto avaliado
> para `kurbo`). Não embrulhar o crate `vtracer` como motor: isso
> importaria outro projeto inteiro, com API própria e licenças/rumo
> próprios, e destruiria o objetivo do projeto (biblioteca nossa,
> reutilizável, com identidade pública própria).

## 1. O que os sistemas de referência ensinam

### 1.1 Potrace (Peter Selinger) — excelência monocromática

- Entrada **binária** (preto/branco). Decomposição de caminho sobre a grade
  de cantos do pixel, com *turn policies* para cantos ambíguos (padrão
  `minority`).
- **Polígono ótimo O(n²)** (`opttolerance`, padrão 0.2) e suavização por
  `alphamax` (padrão 1; 0 = polígono puro, > 4/3 = tudo suave).
- `turdsize` (padrão 2) remove speckles por área do caminho fechado.
- Qualidade de curva excelente, mas: binário apenas, O(n²) limita imagens
  grandes, e o solver ótimo não escala para cor/foto.
- **Lição para o `vector`:** a decomposição de fronteira orientada é a base
  correta; `turdsize`/`alphamax`/`opttolerance` são conceitos que merecem
  equivalentes (`remove_noise`/`smoothing`/`tolerance` já previstos).

### 1.2 VTracer (visioncortex) — referência de arquitetura moderna

Pipeline linear **O(n)** (vs O(n²) do Potrace), com clustering hierárquico
de cor, empilhamento de camadas (painter's algorithm) sem buracos e curva
por remoção de escada + simplificação + spline.

Arquitetura pública atual (vamos espelhar os conceitos, não o código):

```text
image -> Frontend -> ColorFitter -> Compositing -> Optimizer -> SvgWriter -> SVG
                      (Segmentation)                (VectorDoc)
```

- **Frontend** (`Frontend::segment`) — produz `Segmentation`: camadas
  ordenadas (`Layer { paint, mask }`) bottom-to-top. Implementações:
  clustering hierárquico de cor, binário por threshold, watershed.
- **ColorFitter** — reescreve as cores das camadas (identidade, paleta
  fixa, quantização automática k-means/median-cut em OKLab).
- **Compositing** — `Stacked` (traça contornos fechados independentes,
  robusto, pode abrir frestas entre vizinhos suavizados) ou `Mosaic`/
  `Cutout` (fronteira compartilhada ajustada uma única vez: sem frestas)
  via `CurveFitter::fit_open/fit_closed`.
- **CurveFitter** — pixel exato, polígono (Douglas-Peucker simétrico),
  spline (cantos + mínimos quadrados cúbicos sobre o contorno denso, com
  reparametrização por Newton-Raphson e divisão recursiva no maior erro).
- **CurvePass** (simplificação à la paper.js) roda **antes** de montar os
  paths — simplificar depois reabriria frestas.
- **OptimizerPass** sobre `VectorDoc` (quantizar coordenadas, remover
  segmentos redundantes) + **SvgWriter** (relativo/absoluto como couber,
  shorthands `h/v/s`, precisão controlada, agrupamento por fill).
- Tamanho de saída é **métrica com budget testado** contra amostras golden.

### 1.3 Ecossistema Rust avaliado

| Peça | Veredito |
|---|---|
| `image` (image-rs) | **Adotar** para decodificação (PNG/JPEG/WebP/BMP/GIF/TIFF via features), atrás do caminho `trace(path)`. Manter uma API sobre pixels crus (`ColorImage`-like próprio) para consumidores que já decodificaram. |
| `vtracer` (crates.io 0.6.x) | **Não adotar como motor.** Serve como referência de qualidade/oráculo em testes comparativos. Embrulhá-lo importaria API/rumo de outro projeto. |
| `visioncortex` (motor do VTracer) | **Referência de algoritmo**, não dependência: clustering hierárquico e walker são ideias; implementar as nossas sobre IR própria. |
| `imageproc` | Ferramentas pontuais possíveis (filtros), avaliar sob demanda; não é núcleo. |
| `color_quant` (NEUQUANT) | Alternativa de quantização; avaliar vs k-means próprio em OKLab. |
| `contour` (marching squares, port d3) | Referência de extração de contorno; nossa extração será orientada por região (fronteiras entre labels), não isolinhas de campo escalar. |
| `kurbo` (Linebender) | **Candidato forte** para matemática de curvas Bézier (área, flatten, offset); avaliar quando o `CurveFitter` spline entrar. Não acoplar cedo. |
| `geo` / `geo-types` | Não necessários no núcleo; geometria própria (pontos/curvas) basta. |
| `img2svg` | Não é referência de arquitetura (projeto pequeno, escopo distinto); ignorar como base. |

Licenças: tudo acima é MIT/Apache-2.0, compatível com o MIT do `vector`.
Regra permanente: **toda dependência nova precisa de justificativa no PR e
de checagem de licença/manutenção** — biblioteca pública não pode virar
refém de crate abandonado.

## 2. Arquitetura proposta do `vector`

Mesmos dois crates de hoje (`vector` lib + `img2svg-cli`), com a lib
organizada internamente em estágios espelhando o VTracer, mas com IR e API
nossas:

```text
crates/img2svg/src/
├── lib.rs        API pública: trace / trace_pixels / parse_svg, Error
├── options.rs    VectorizeOptions, VectorizePreset (resolução de preset)
├── raster.rs     RasterImage próprio (pixels RGBA8) + decode (feature "raster";
│                 o nome evita colisão com o crate `image`)
├── segment.rs    Segmentation/Layer/Paint (IR 1) + frontends
├── color.rs      quantização (k-means em OKLab, paleta fixa)
├── contour.rs    extração de fronteiras orientadas por região (path walking)
├── curve.rs      simplificação (Douglas-Peucker) + ajuste cúbico/spline
├── doc.rs        VectorDoc/Shape/MultiPath (IR 2)
├── optimize.rs   passes: quantize (2 casas), remove zero-length, achata retas,
│                 funde colineares e remove a linha de fecho
├── svg.rs        SvgWriter (2 casas, H/V, grouping por fill, determinístico)
└── error.rs      Error
```

### 2.1 API pública (evolução sem quebra do contrato atual)

- `trace(path, &options) -> Result<SvgDocument, Error>` — já existe; passa
  a executar o pipeline (com feature `raster`). Sem a feature, erro claro.
- `trace_pixels(&RasterImage, &options)` — **novo**: para quem já tem os
  pixels (desktop/web/serviço), sem tocar em disco. Essencial para a lib
  ser reutilizável de verdade e testável sem arquivos.
- `parse_svg` — mantido.
- `VectorizeOptions` ganha campos novos quando os estágios entrarem
  (ex.: `mode: Stacked`, `curve_precision`), sempre aditivos; presets
  resolvem defaults por estágio.
- Tudo continua: sem I/O escondido, sem print, sem env, `unsafe` forbidden.

### 2.2 Estágios do pipeline (v1.0)

```text
RasterImage
  -> [1] Pré-processamento: alpha keying (alpha_threshold), invert,
         redução inicial de cor (color_precision)
  -> [2] Frontend (segmentação):
           - BinaryFrontend  (threshold; ideal P&B, logos, scans)
           - ColorFrontend   (clustering hierárquico por cor)
         saída: Segmentation (camadas bottom-to-top)
  -> [3] ColorFitter: snap de paleta / AutoQuantize (max_colors, OKLab)
  -> [4] Compositing Stacked (v1.0): contorno fechado por camada
         (walking -> simplificação -> spline)  [Mosaic/Cutout = pós-1.0]
  -> [5] Optimizer: quantização de coordenadas, limpeza
  -> [6] SvgWriter: <rect> de fundo (entrada opaca), path data compacto,
         <g fill> por cor, viewBox
```

Decisões de desenho importantes:

1. **Camadas, não mapa de labels, como saída do frontend.** No modo
   stacked as camadas se sobrepõem legitimamente (cada cluster fino é
   pintado sobre o pai); um label map achataria isso e perderia informação.
   O `LabelMap` achatado só será derivado se/quando o mosaic entrar.
2. **Speckle é parâmetro de segmentação, não filtro posterior.** No
   VTracer, `good_min_area` decide durante o clustering se um patch pequeno
   é absorvido pelo vizinho (cor média) ou vira camada — muito melhor que
   descartar depois. Nosso `remove_noise` deve mapear para esse papel.
3. **Simplificação de curva antes de montar paths.** Tunnel de `smoothing`
   e `tolerance` atua no estágio de curva; passes de otimização posteriores
   só limpam/quantizam (nunca re-ajustam geometria).
4. **Stacked primeiro, seam-free depois.** Stacked é simples e robusto;
   frestas sub-pixel entre vizinhos são um problema conhecido e aceitável
   na v1.0. Mosaic (`fit_open` de fronteira compartilhada) é melhoria de
   qualidade planejada, não requisito de lançamento.
5. **Orçamento de tamanho como teste.** Cada imagem golden terá budget de
   bytes e de nº de nós; regressão quebra o CI (lição direta do VTracer).
6. **Determinismo:** mesma entrada + mesmas opções ⇒ mesmo SVG, byte a
   byte (ordenação estável de camadas/cores, sem HashMap iterado em saída).

## 3. Mapeamento preset -> estágio

| Preset | Frontend | Cores | Curva | Observação |
|---|---|---|---|---|
| `balanced` | color-cluster | auto (oklab k-means, teto moderado) | spline + simplify moderado | logos/ícones/ilustração |
| `smooth` | color-cluster | menos cores | spline agressiva (`smoothing` alto, `tolerance` alto) | formas orgânicas |
| `detail` | color-cluster | mais cores | simplify leve (`tolerance` baixo) | pixel art, detalhes finos |

Os campos públicos (`colors`, `smoothing`, `tolerance`, ...) continuam
sendo override por campo sobre o preset resolvido.

## 4. Roteiro de implementação (marcos)

### M1 — Núcleo monocromático ponta a ponta *(concluído na 0.1.0)*
- `RasterImage` + decodificação PNG via `image` (feature `raster`).
- `BinaryFrontend`: threshold + `alpha_threshold` + `invert`.
- Extração de fronteira orientada (walking) + `turdsize`-like via área.
- Simplificação Douglas-Peucker + ajuste cúbico simples (cantos preservados).
- `SvgWriter` mínimo (absoluto, 2 casas) + `trace()` ligado.
- **Saída do marco:** `vector logo_pb.png` gera SVG legível; testes com
  imagens sintéticas (círculo, quadrado, anel com buraco, duas formas).

### M2 — Cor *(concluído na 0.1.0)*
- Chaveamento de transparência por alfa; em imagens opacas, fundo
  dominante detectado por bins de 5 bits na borda (tolera ruído de JPEG).
  Sem cor dominante, a polaridade vem da luminância média da borda.
- Fundo detectado vira um `<rect>` de página inteira no SVG; sem ele um
  fundo escuro com texto claro perderia o contraste.
- Paleta k-means++ determinística em OKLab, limitada por `colors`/preset;
  cor de cada camada é a média dos pixels originais.
- A paleta é calculada só nos pixels de miolo (erosão de raio 2 com
  tolerância de cor), não na franja de anti-aliasing; centros mais próximos
  que 0,04 em OKLab são fundidos. Sem isso, imagens com borda suave gastam
  as cores em tons intermediários e geram centenas de formas minúsculas.
- `remove_noise`: despeckle 3×3 (só pixels isolados), filtro de moda
  espacial com maioria de 2/3 (preserva cantos e linhas finas) e absorção
  de regiões menores que 1/16384 da imagem pelo vizinho majoritário.
- Buracos: todos os subpaths de uma cor vão no mesmo `<path>` com
  `fill-rule="evenodd"`; paths separados não se anulariam.

### M3 — Qualidade de curva e otimização *(concluído na 0.1.0)*
- Douglas-Peucker para detectar cantos e reduzir vértices; o ajuste cúbico
  é feito **por mínimos quadrados (algoritmo de Schneider) sobre o contorno
  denso**, não interpolando os vértices. A curva passa pelo meio dos degraus
  de 1 px da fronteira, o que remove o serrilhado sem mover os cantos. O erro
  máximo do ajuste é a própria `tolerance`; `smoothing` encurta as alças.
  Cantos só são preservados quando os dois lados são longos (degraus de
  escada têm lados curtos e são suavizados).
- `OptimizerPass`: quantização, remoção de segmentos/colineares, writer
  com `H`/`V` e grouping `<g fill>`, budgets golden no CI.

### M4 — Robustez de lib (pré-1.0)
- `trace_pixels` e `RasterImage` públicos (feito); faltam limites de
  entrada (dimensões/px máximos configuráveis) e erros mais finos.
- MSRV declarada (1.88, exigida pelo `image` 0.25) e testada no CI;
  docs.rs limpo, exemplos compiláveis, `cargo deny` (licenças), fuzz leve
  no decodificador.
- CLI: flags novas só se mapearem 1:1 às opções da lib.

### M5 — v1.0.0
Interface pública congelada (mudanças só aditivas), CHANGELOG, matriz de
plataformas testada (Linux/macOS/Windows), release source + binaries,
critérios de aceite abaixo.

### Pós-1.0 (planejado, não bloqueia)
Mosaic seam-free; watershed para fotos; paleta fixa via API/CLI; gradients;
WASM bindings; otimização de performance (paralelismo por camada).

## 5. Critérios de aceite da v1.0.0

- [ ] PNG/JPEG/WebP/BMP de entrada, P&B e cor, com e sem alfa.
- [ ] Presets `balanced/smooth/detail` + overrides por campo estáveis.
- [ ] Determinismo byte a byte; budgets de tamanho/nós nas goldens.
- [ ] Lib utilizável sem disco (`trace_pixels`) e sem `unsafe`.
- [ ] Erros tipados documentados; CLI com códigos de saída estáveis.
- [ ] CI verde em Linux/macOS/Windows; MSRV testado; licença MIT mantida.
- [ ] Zero dependência sem justificativa/licença checada.

## Referências

- Potrace: https://potrace.sourceforge.net/
- VTracer: https://github.com/visioncortex/vtracer (docs em `docs/design/`)
- `image`: https://github.com/image-rs/image
- `kurbo`: https://github.com/Linebender/kurbo
