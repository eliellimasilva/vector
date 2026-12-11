//! # vector
//!
//! Biblioteca open-source e multiplataforma para vetorização de imagens
//! raster em SVG.
//!
//! Este crate é a **biblioteca** do projeto: não contém nenhuma interface de
//! linha de comando. Consumidores (outros projetos, aplicações desktop/web,
//! serviços) devem depender apenas deste crate e implementar suas próprias
//! interfaces sobre a API pública aqui definida. O binário `vector`
//! distribuído pelo crate `vector-cli` é apenas um consumidor desta API —
//! veja `crates/vector-cli` para um exemplo completo de uso.
//!
//! ## Pipeline
//!
//! ```text
//! RasterImage -> segmentação -> contornos -> curvas -> SVG
//! ```
//!
//! A decodificação de arquivos (PNG/JPEG/WebP/BMP) fica atrás da feature
//! `raster`, ligada por padrão. Sem ela o crate continua compilando e a
//! pipeline pode ser alimentada por outro consumidor; [`trace`] retorna
//! [`Error::NotImplemented`] nesse caso.
//!
//! O pipeline segmenta a imagem em camadas de cor (paleta quantizada em
//! OKLab), extrai contornos orientados por camada, simplifica e ajusta
//! cúbicas com cantos preservados, otimiza os paths e escreve um SVG
//! agrupado por cor. Regiões pequenas (ruído) são absorvidas pelo vizinho
//! durante a segmentação. O resultado é determinístico: mesma entrada com
//! as mesmas opções gera exatamente o mesmo SVG.
//!
//! ## Exemplo (contrato de uso pretendido)
//!
//! ```no_run
//! use img2svg::{trace, VectorizeOptions};
//! use std::path::Path;
//!
//! # fn main() -> Result<(), img2svg::Error> {
//! let options = VectorizeOptions::default();
//! let svg = trace(Path::new("entrada.png"), &options)?;
//! println!("{}", svg.as_str());
//! # Ok(())
//! # }
//! ```

use std::fmt;
use std::path::{Path, PathBuf};

/// Teto de cores para a paleta. Limita custo de quantização e mantém os
/// rótulos de camada em `u16` com folga.
const MAX_COLORS: u32 = 256;

mod color;
mod contour;
mod curve;
mod optimize;
mod pipeline;
mod raster;
mod segment;
mod svg;

pub use raster::RasterImage;

/// Preset de qualidade que agrupa os parâmetros do pipeline.
///
/// Presets são pontos de partida convenientes; qualquer campo pode ser
/// ajustado individualmente via [`VectorizeOptions`] para um resultado sob
/// medida.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VectorizePreset {
    /// Fronteira nítida, adequado para logos, ícones e grafismos com cores
    /// sólidas. Prioriza fidelidade à forma.
    #[default]
    Balanced,
    /// Prioriza poucos nós e curvas suaves. Bom para formas orgânicas,
    /// ilustrações e desenhos à mão.
    Smooth,
    /// Prioriza fidelidade aos pixels, preservando detalhes finos e
    /// pequenas formas mesmo ao custo de nós extras.
    Detail,
}

impl VectorizePreset {
    /// Nome estável do preset, usado pelo CLI em `--preset <NOME>`.
    pub fn as_str(&self) -> &'static str {
        match self {
            VectorizePreset::Balanced => "balanced",
            VectorizePreset::Smooth => "smooth",
            VectorizePreset::Detail => "detail",
        }
    }

    /// Converte o nome estável (case-insensitive) em preset.
    ///
    /// Retorna `None` para nomes desconhecidos; cabe à camada de interface
    /// (ex.: o CLI) traduzir isso em erro de uso.
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "balanced" => Some(VectorizePreset::Balanced),
            "smooth" => Some(VectorizePreset::Smooth),
            "detail" => Some(VectorizePreset::Detail),
            _ => None,
        }
    }
}

/// Opções de vetorização.
///
/// Os campos são públicos de propósito: consumidores podem construir um
/// valor com [`VectorizeOptions::default()`] e ajustar apenas o que
/// precisam, ou montar a struct literalmente.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorizeOptions {
    /// Preset de qualidade que define os valores-base do pipeline.
    pub preset: VectorizePreset,
    /// Número máximo de cores distintas no resultado. `None` usa o valor
    /// do preset: 16 (`balanced`), 8 (`smooth`) ou 32 (`detail`).
    pub colors: Option<u32>,
    /// Suavização das curvas, de `0.0` a `1.0`. Escala o comprimento das
    /// alças de Bézier: valores maiores produzem contornos mais suaves, ao
    /// custo de desviar da forma original. `0.0` desliga a suavização (a
    /// saída é o polígono simplificado). Cantos fechados permanecem nítidos
    /// em qualquer valor.
    pub smoothing: f32,
    /// Desvio máximo permitido (em pixels) entre a curva ajustada e o
    /// contorno original. Valores menores = mais fiéis e mais nós.
    pub tolerance: f32,
    /// Opacidade mínima (0.0–1.0) para um pixel ser considerado parte da
    /// forma. Abaixo disso, o pixel é tratado como transparente.
    pub alpha_threshold: f32,
    /// Se `true`, remove ilhas de cor muito pequenas (ruído/speckle) antes
    /// do tracing.
    pub remove_noise: bool,
    /// Se `true`, inverte a imagem (útil para scans preto sobre branco
    /// quando se deseja vetorizar só o fundo).
    pub invert: bool,
}

impl Default for VectorizeOptions {
    fn default() -> Self {
        Self {
            preset: VectorizePreset::default(),
            colors: None,
            smoothing: 1.0,
            tolerance: 1.0,
            alpha_threshold: 0.5,
            remove_noise: true,
            invert: false,
        }
    }
}

impl VectorizeOptions {
    /// Cria opções a partir de um preset, aplicando os valores-base de
    /// curva do preset e mantendo os demais defaults.
    ///
    /// - `balanced`: tolerância 1.0 px, suavização 1.0 (referência para
    ///   logos e ícones);
    /// - `smooth`: tolerância 2.0 px (menos nós, curvas mais amplas);
    /// - `detail`: tolerância 0.4 px e suavização 0.6 (fidelidade ao
    ///   pixel, menos arredondamento).
    pub fn with_preset(preset: VectorizePreset) -> Self {
        let (tolerance, smoothing) = match preset {
            VectorizePreset::Balanced => (1.0, 1.0),
            VectorizePreset::Smooth => (2.0, 1.0),
            VectorizePreset::Detail => (0.4, 0.6),
        };
        Self {
            preset,
            tolerance,
            smoothing,
            ..Self::default()
        }
    }

    /// Número máximo de cores efetivo (valor explícito ou padrão do
    /// preset).
    pub(crate) fn max_colors(&self) -> usize {
        match self.colors {
            Some(colors) => colors as usize,
            None => match self.preset {
                VectorizePreset::Balanced => 16,
                VectorizePreset::Smooth => 8,
                VectorizePreset::Detail => 32,
            },
        }
    }
}

/// Erros da biblioteca.
///
/// A biblioteca nunca faz `process::exit`, nunca imprime em stdout/stderr e
/// nunca lê variáveis de ambiente: cabe ao consumidor decidir como exibir o
/// erro (o CLI traduz cada variante para uma mensagem e um código de saída).
#[derive(Debug)]
pub enum Error {
    /// O arquivo de entrada não foi encontrado ou não pôde ser lido.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// A entrada não é uma imagem raster reconhecida/decodificável.
    UnsupportedFormat {
        path: PathBuf,
        format: Option<String>,
    },
    /// Opções inválidas (ex.: thresholds fora do intervalo).
    InvalidOptions(String),
    /// Imagem em memória inválida (dimensões ou quantidade de pixels
    /// incompatível).
    InvalidImage(String),
    /// A funcionalidade ainda não foi implementada nesta versão.
    NotImplemented(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { path, source } => {
                write!(f, "não foi possível ler {}: {source}", path.display())
            }
            Error::UnsupportedFormat { path, format } => match format {
                Some(format) => {
                    write!(f, "{}: formato não suportado ({format})", path.display())
                }
                None => write!(f, "{}: formato não reconhecido", path.display()),
            },
            Error::InvalidOptions(message) => write!(f, "opções inválidas: {message}"),
            Error::InvalidImage(message) => write!(f, "imagem inválida: {message}"),
            Error::NotImplemented(what) => write!(f, "não implementado: {what}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Resultado de [`trace`]/[`parse_svg`]: um documento SVG como texto.
///
/// Wrapper tipado sobre `String` para que futuras versões possam carregar
/// metadados (número de nós, dimensões, regiões) sem quebrar quem só
/// precisa do markup. Use [`SvgDocument::as_str`] ou `to_string()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgDocument(String);

impl SvgDocument {
    /// Cria um documento a partir de um markup SVG já pronto.
    pub fn new(svg: impl Into<String>) -> Self {
        Self(svg.into())
    }

    /// O markup SVG completo, incluindo a declaração `<?xml ...?>`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consome o wrapper e devolve o markup SVG.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl fmt::Display for SvgDocument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<SvgDocument> for String {
    fn from(document: SvgDocument) -> String {
        document.0
    }
}

/// Vetoriza a imagem raster em `input` e devolve o SVG resultante.
///
/// Ponto de entrada principal da biblioteca — é ele que o CLI chama
/// internamente. Decodifica PNG/JPEG/WebP/BMP (feature `raster`) e executa
/// o pipeline completo.
///
/// A execução é determinística: a mesma entrada com as mesmas opções
/// produz exatamente o mesmo SVG.
///
/// # Erros
///
/// - [`Error::Io`] se `input` não existe ou não pode ser lido.
/// - [`Error::UnsupportedFormat`] se o conteúdo não é uma imagem raster
///   reconhecida.
/// - [`Error::InvalidOptions`] se `options` contém valores fora do
///   intervalo válido.
/// - [`Error::NotImplemented`] se o crate foi compilado sem a feature
///   `raster`.
pub fn trace(input: &Path, options: &VectorizeOptions) -> Result<SvgDocument, Error> {
    validate_options(options)?;
    if !input.is_file() {
        return Err(Error::Io {
            path: input.to_path_buf(),
            source: std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "arquivo de entrada não encontrado",
            ),
        });
    }

    #[cfg(feature = "raster")]
    {
        let image = raster::RasterImage::load(input)?;
        Ok(pipeline::vectorize(&image, options))
    }

    #[cfg(not(feature = "raster"))]
    {
        Err(Error::NotImplemented(
            "decodificação de imagens raster (ative a feature \"raster\")",
        ))
    }
}

/// Vetoriza uma imagem já em memória (RGBA8).
///
/// É o ponto de entrada para consumidores que decodificaram a imagem por
/// conta própria (apps desktop/web, serviços) e para testes: não toca em
/// disco nem depende da feature `raster`.
///
/// ```
/// use img2svg::{trace_pixels, RasterImage, VectorizeOptions};
///
/// # fn main() -> Result<(), img2svg::Error> {
/// let image = RasterImage::from_rgba8(1, 1, &[0, 0, 0, 255])?;
/// let svg = trace_pixels(&image, &VectorizeOptions::default())?;
/// assert!(svg.as_str().starts_with("<?xml"));
/// # Ok(())
/// # }
/// ```
///
/// # Erros
///
/// - [`Error::InvalidOptions`] se `options` contém valores fora do
///   intervalo válido.
pub fn trace_pixels(image: &RasterImage, options: &VectorizeOptions) -> Result<SvgDocument, Error> {
    validate_options(options)?;
    Ok(pipeline::vectorize(image, options))
}

/// Analisa um SVG existente e devolve-o como [`SvgDocument`].
///
/// Existe para simetria com [`trace`] e para os casos em que um consumidor
/// já tem o markup em mãos (ex.: re-otimizar um SVG). Por enquanto apenas
/// valida/normaliza o texto mínimo.
pub fn parse_svg(svg: &str) -> Result<SvgDocument, Error> {
    let trimmed = svg.trim();
    if !(trimmed.starts_with("<?xml") || trimmed.starts_with("<svg")) {
        return Err(Error::InvalidOptions(
            "esperado um documento SVG (<?xml ...?> ou <svg ...>)".to_string(),
        ));
    }
    Ok(SvgDocument::new(trimmed.to_string()))
}

fn validate_options(options: &VectorizeOptions) -> Result<(), Error> {
    if !(0.0..=1.0).contains(&options.alpha_threshold) {
        return Err(Error::InvalidOptions(format!(
            "alpha_threshold deve estar entre 0.0 e 1.0 (recebido {})",
            options.alpha_threshold
        )));
    }
    if !(0.0..=1.0).contains(&options.smoothing) || !options.smoothing.is_finite() {
        return Err(Error::InvalidOptions(format!(
            "smoothing deve estar entre 0.0 e 1.0 (recebido {})",
            options.smoothing
        )));
    }
    if options.tolerance <= 0.0 || !options.tolerance.is_finite() {
        return Err(Error::InvalidOptions(format!(
            "tolerance deve ser > 0 (recebido {})",
            options.tolerance
        )));
    }
    if let Some(colors) = options.colors {
        if colors == 0 {
            return Err(Error::InvalidOptions(
                "colors deve ser >= 1 quando informado".to_string(),
            ));
        }
        if colors > MAX_COLORS {
            return Err(Error::InvalidOptions(format!(
                "colors deve ser <= {MAX_COLORS} (recebido {colors})"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_names_roundtrip() {
        for preset in [
            VectorizePreset::Balanced,
            VectorizePreset::Smooth,
            VectorizePreset::Detail,
        ] {
            assert_eq!(VectorizePreset::from_name(preset.as_str()), Some(preset));
        }
        assert_eq!(
            VectorizePreset::from_name("SMOOTH"),
            Some(VectorizePreset::Smooth)
        );
        assert_eq!(VectorizePreset::from_name("nope"), None);
    }

    #[test]
    fn defaults_are_valid() {
        assert!(validate_options(&VectorizeOptions::default()).is_ok());
    }

    #[test]
    fn invalid_options_are_rejected() {
        let out_of_range = VectorizeOptions {
            alpha_threshold: 1.5,
            ..VectorizeOptions::default()
        };
        assert!(validate_options(&out_of_range).is_err());
        let no_colors = VectorizeOptions {
            colors: Some(0),
            ..VectorizeOptions::default()
        };
        assert!(validate_options(&no_colors).is_err());
        let too_many_colors = VectorizeOptions {
            colors: Some(MAX_COLORS + 1),
            ..VectorizeOptions::default()
        };
        assert!(validate_options(&too_many_colors).is_err());
    }

    #[test]
    fn trace_reports_missing_file() {
        let err = trace(Path::new("nao-existe.png"), &VectorizeOptions::default())
            .expect_err("arquivo ausente deve falhar");
        assert!(matches!(err, Error::Io { .. }));
    }

    #[test]
    fn parse_svg_accepts_minimal_documents() {
        assert!(parse_svg("<svg xmlns=\"http://www.w3.org/2000/svg\"/>").is_ok());
        assert!(parse_svg("não é um svg").is_err());
    }
}
