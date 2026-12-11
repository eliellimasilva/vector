# Especificação do CLI — `vector`

O binário `vector` é a interface de linha de comando do projeto. Ele é
**apenas** a camada de apresentação: traduz argumentos para
`vector::VectorizeOptions`, chama a biblioteca (`vector::trace`) e traduz o
resultado para stdout/arquivo + código de saída. Nenhuma regra de
vetorização vive no CLI.

## Sinopse

```text
img2svg [OPÇÕES] <INPUT>
```

## Argumentos

| Argumento | Descrição |
|---|---|
| `<INPUT>` | Imagem raster de entrada (obrigatório). Formatos suportados serão definidos junto ao decodificador do pipeline (PNG/JPEG/WebP/...). |
| `-o, --output <OUTPUT>` | Caminho do SVG de saída. Omitido: `<INPUT>.svg` ao lado da entrada. |
| `--stdout` | Escreve o SVG em stdout em vez de arquivo. Incompatível com `--output`. |
| `-p, --preset <PRESET>` | `balanced` (padrão), `smooth` ou `detail`. Ver presets abaixo. |
| `-c, --colors <N>` | Número máximo de cores no resultado. Omitido = padrão do preset (16/8/32). |
| `-s, --smoothing <0..1>` | Suavização das curvas (0 = desligada; 1 = alças de Bézier completas). |
| `-t, --tolerance <PX>` | Tolerância de ajuste da curva em pixels (menor = mais fiel, mais nós). |
| `--alpha-threshold <0..1>` | Opacidade mínima para um pixel contar como forma. |
| `--no-remove-noise` | Não remover ilhas de cor pequenas (ruído/speckle). Por padrão, remove. |
| `--invert` | Inverter a imagem antes de vetorizar. |
| `-v, --verbose` | Saída detalhada (opções resolvidas) em stderr. |
| `-q, --quiet` | Silencia mensagens informativas (erros continuam em stderr). |
| `-h, --help` / `-V, --version` | Ajuda / versão. |

## Presets

| Preset | Uso | Características |
|---|---|---|
| `balanced` (padrão) | Logos, ícones, grafismos com cores sólidas | Fronteira nítida, fidelidade à forma |
| `smooth` | Ilustrações, formas orgânicas, desenhos à mão | Curvas suaves, poucos nós |
| `detail` | Preservar detalhes finos e pequenas formas | Fidelidade aos pixels, mais nós |

Qualquer campo de qualidade pode ser ajustado individualmente sobre o
preset (ex.: `--preset smooth --colors 8 --tolerance 0.5`).

## Exemplos

```bash
# Conversão simples: logo.png -> logo.svg
img2svg logo.png

# Saída em caminho específico, com preset e limite de cores
img2svg -p smooth -c 16 -o saida.svg foto.png

# Para um pipeline (stdout limpo, sem mensagens em stdout)
img2svg --stdout logo.png > logo.svg

# Ver as opções resolvidas
img2svg -v --alpha-threshold 0.3 scan.png
```

## Saída e códigos de saída

- **stdout** carrega *somente* o SVG quando `--stdout` é usado. Mensagens
  informativas e erros vão sempre para **stderr**.
- Códigos de saída (contrato estável para scripts):

| Código | Significado |
|---|---|
| `0` | Sucesso |
| `1` | Erro da biblioteca (opções inválidas, formato não suportado, não implementado) |
| `2` | Erro de uso (argumentos inválidos — emitido pelo `clap`) |
| `3` | Erro de E/S (entrada não encontrada, falha de leitura/escrita) |

## Status (0.1.0)

O pipeline está ligado ponta a ponta: o CLI decodifica PNG/JPEG/WebP/BMP,
separa forma e fundo (alfa ou cor de fundo dominante), quantiza a paleta em
OKLab, extrai e simplifica contornos por camada de cor, ajusta curvas,
otimiza os paths e escreve o SVG agrupado por `fill`. O fundo detectado é
pintado como `<rect>` e buracos ficam no mesmo path com `evenodd`. O
resultado é determinístico; ruído é filtrado e regiões pequenas são
absorvidas pelo vizinho.

O próximo passo é robustez de biblioteca (limites de entrada, fuzz) e o
congelamento da API para a 1.0; o modo seam-free pós-1.0 está no roteiro de
[`ARCHITECTURE.md`](ARCHITECTURE.md).
