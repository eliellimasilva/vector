# vector

Projeto multiplataforma com foco em vetorização de imagens.

> **Status:** em desenvolvimento inicial (0.1.0). O pipeline já funciona
> ponta a ponta com cor: PNG/JPEG/WebP/BMP → paleta em OKLab → camadas →
> contornos → curvas → SVG agrupado por cor. Testes golden com orçamento de
> tamanho e CI multiplataforma estão no lugar; faltam robustez de lib
> (limites de entrada, fuzz) e o congelamento da API para a 1.0 — veja
> [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Objetivo

O `vector` oferece uma forma acessível de converter imagens rasterizadas em gráficos vetoriais (SVG), com uma experiência consistente entre diferentes plataformas.

## Arquitetura

O projeto é um **workspace Rust** com dois crates separados de propósito:

```text
crates/
├── vector/       Biblioteca: API pública de vetorização, reutilizável por qualquer projeto
└── img2svg-cli/   Binário `vector`: apenas a interface de linha de comando
```

| Crate | Papel | Quem depende dele |
|---|---|---|
| `vector` | Biblioteca (sem CLI, sem leitura de terminal/ambiente) | Outros projetos, apps desktop/web, serviços, ferramentas |
| `img2svg-cli` | Binário `vector` — traduz argumentos → opções → biblioteca → arquivo/stdout | Usuários de terminal |

A separação é a decisão central do projeto: **a biblioteca não sabe que o
CLI existe**. O CLI é um consumidor dela, como qualquer outro projeto pode
ser.

## Uso da biblioteca

```rust
use vector::{trace, VectorizeOptions};

let options = VectorizeOptions::default();
let svg = trace(std::path::Path::new("entrada.png"), &options)?;
println!("{}", svg.as_str());
```

Quem já decodificou a imagem (apps desktop/web, serviços) usa
`trace_pixels`, sem tocar em disco:

```rust
use vector::{trace_pixels, RasterImage, VectorizeOptions};

let image = RasterImage::from_rgba8(width, height, &rgba_bytes)?;
let svg = trace_pixels(&image, &VectorizeOptions::default())?;
```

Erros são valores retornados (`vector::Error`): a biblioteca nunca imprime,
nunca sai do processo e nunca lê variáveis de ambiente — cabe ao consumidor
decidir como exibir o problema.

A decodificação de arquivos vem da feature `raster`, ligada por padrão
(PNG/JPEG/WebP/BMP). Quem já tem os pixels em mãos pode compilar com
`default-features = false` e usar `trace_pixels` sem depender do crate
`image`.

## Uso pelo CLI

```bash
# entrada.png -> entrada.svg
cargo run -p img2svg-cli -- entrada.png

# Opções úteis
img2svg -p smooth -c 16 -o saida.svg foto.png
img2svg --stdout logo.png > logo.svg
img2svg -v scan.png
```

O resultado é determinístico: a mesma entrada com as mesmas opções gera
exatamente o mesmo SVG. A paleta é quantizada em OKLab (16 cores no preset
`balanced`, 8 no `smooth`, 32 no `detail`; ajustável com `--colors`) e cada
região vira um path preenchido com sua cor média. Em imagens opacas, o
fundo dominante é pintado como um `<rect>` (senão um fundo escuro com texto
claro ficaria invisível) e buracos usam `fill-rule="evenodd"` no mesmo
path da forma. Ruído de JPEG/AA é filtrado antes da segmentação, e regiões
pequenas são absorvidas pelo vizinho.

A especificação completa do CLI (sinopse, presets, exemplos e códigos de
saída) está em [`docs/CLI.md`](docs/CLI.md). O desenho do pipeline e o
roteiro de implementação até a v1.0.0 estão em
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Estrutura do repositório

```text
.
├── Cargo.toml            Workspace (membros: vector + img2svg-cli)
├── crates/
│   ├── vector/           Biblioteca pública
│   └── img2svg-cli/       Binário `vector`
├── docs/
│   ├── CLI.md            Especificação do CLI
│   └── ARCHITECTURE.md   Pipeline e roteiro até a v1.0.0
└── .github/workflows/    CI (testes multiplataforma, lint e MSRV)
```

## Contribuições

Sugestões, relatos de problemas e contribuições são bem-vindos. Abra uma issue para discutir uma ideia ou relatar um problema antes de iniciar uma mudança maior.

## Licença

Distribuído sob a licença MIT. Consulte o arquivo [LICENSE](LICENSE) para ver o texto completo.
