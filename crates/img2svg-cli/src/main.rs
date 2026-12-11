//! Binário `vector` — interface de linha de comando do projeto Vector.
//!
//! Este crate é **apenas** a camada de apresentação: ele traduz argumentos
//! do terminal para [`img2svg::VectorizeOptions`], chama a biblioteca
//! [`img2svg::trace`] e traduz o resultado ([`img2svg::SvgDocument`] ou
//! [`img2svg::Error`]) para stdout/arquivo e código de saída. Nenhuma regra
//! de vetorização vive aqui — quem precisar vetorizar de outro lugar
//! (desktop, web, serviço) deve depender diretamente do crate `vector`.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{builder::PossibleValuesParser, Parser, ValueEnum};

/// Converte imagens raster em gráficos vetoriais (SVG).
#[derive(Debug, Parser)]
#[command(name = "img2svg", version, about, long_about = None, propagate_version = true)]
struct Cli {
    /// Imagem raster de entrada (ex.: entrada.png).
    #[arg(value_name = "INPUT")]
    input: PathBuf,

    /// Caminho do SVG de saída. Se omitido, usa `<INPUT>.svg` ao lado da
    /// entrada.
    #[arg(short, long, value_name = "OUTPUT")]
    output: Option<PathBuf>,

    /// Escrever o SVG em stdout em vez de um arquivo (incompatível com
    /// --output).
    #[arg(long, conflicts_with = "output")]
    stdout: bool,

    /// Preset de qualidade: balanced (fiel a logos/ícones), smooth
    /// (curvas suaves, menos nós) ou detail (fidelidade aos pixels).
    #[arg(short, long, value_name = "PRESET", default_value_t = PresetArg::Balanced)]
    preset: PresetArg,

    /// Número máximo de cores no resultado (ex.: --colors 16). Omitido =
    /// escolha automática do preset.
    #[arg(short, long, value_name = "N")]
    colors: Option<u32>,

    /// Suavização das curvas, de 0.0 a 1.0 (0 = desligada, 1 = alças
    /// completas).
    #[arg(short, long, value_name = "0..1")]
    smoothing: Option<f32>,

    /// Tolerância de ajuste da curva em pixels (menor = mais fiel e mais
    /// nós).
    #[arg(short, long, value_name = "PX")]
    tolerance: Option<f32>,

    /// Opacidade mínima (0.0–1.0) para um pixel contar como forma.
    #[arg(long, value_name = "0..1")]
    alpha_threshold: Option<f32>,

    /// Não remover ilhas de cor pequenas (ruído). Por padrão, ruído é
    /// removido.
    #[arg(long = "no-remove-noise")]
    keep_noise: bool,

    /// Inverter a imagem antes de vetorizar.
    #[arg(long)]
    invert: bool,

    /// Saída detalhada (progresso e estatísticas) em stderr.
    #[arg(short, long)]
    verbose: bool,

    /// Silenciar avisos e mensagens informativas (erros continuam).
    #[arg(short, long, conflicts_with = "verbose")]
    quiet: bool,
}

/// Presets expostos no CLI. Espelha `img2svg::VectorizePreset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum PresetArg {
    /// Fronteira nítida para logos e ícones.
    Balanced,
    /// Curvas suaves, menos nós (formas orgânicas).
    Smooth,
    /// Fidelidade aos pixels e detalhes finos.
    Detail,
}

impl std::fmt::Display for PresetArg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            PresetArg::Balanced => "balanced",
            PresetArg::Smooth => "smooth",
            PresetArg::Detail => "detail",
        };
        f.write_str(name)
    }
}

impl From<PresetArg> for img2svg::VectorizePreset {
    fn from(preset: PresetArg) -> Self {
        match preset {
            PresetArg::Balanced => img2svg::VectorizePreset::Balanced,
            PresetArg::Smooth => img2svg::VectorizePreset::Smooth,
            PresetArg::Detail => img2svg::VectorizePreset::Detail,
        }
    }
}

/// Códigos de saída estáveis do CLI.
///
/// Fazem parte do contrato público: scripts podem depender deles.
mod exit_code {
    pub const SUCCESS: u8 = 0;
    /// Erro de uso (argumentos inválidos, arquivos não encontrados): o
    /// `clap` já sai com 2 nesses casos; este código cobre erros
    /// retornados pela biblioteca.
    pub const LIBRARY_ERROR: u8 = 1;
    pub const IO_ERROR: u8 = 3;
}

/// Mensagens informativas vão para stderr (respeitando --quiet); nunca para
/// stdout, para que `--stdout` jamais seja poluído.
fn info(quiet: bool, message: &str) {
    if !quiet {
        eprintln!("{message}");
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    ExitCode::from(run(&cli))
}

fn run(cli: &Cli) -> u8 {
    if !cli.input.is_file() {
        eprintln!(
            "erro: arquivo de entrada não encontrado: {}",
            cli.input.display()
        );
        return exit_code::IO_ERROR;
    }

    let mut options = img2svg::VectorizeOptions::with_preset(cli.preset.into());
    if let Some(colors) = cli.colors {
        options.colors = Some(colors);
    }
    if let Some(smoothing) = cli.smoothing {
        options.smoothing = smoothing;
    }
    if let Some(tolerance) = cli.tolerance {
        options.tolerance = tolerance;
    }
    if let Some(alpha_threshold) = cli.alpha_threshold {
        options.alpha_threshold = alpha_threshold;
    }
    options.remove_noise = !cli.keep_noise;
    options.invert = cli.invert;

    if cli.verbose && !cli.quiet {
        eprintln!(
            "img2svg: preset={} colors={:?} smoothing={} tolerance={} alpha_threshold={} remove_noise={} invert={}",
            options.preset.as_str(),
            options.colors,
            options.smoothing,
            options.tolerance,
            options.alpha_threshold,
            options.remove_noise,
            options.invert,
        );
    }

    let document = match img2svg::trace(&cli.input, &options) {
        Ok(document) => document,
        Err(img2svg::Error::Io { path, source }) => {
            eprintln!("erro: não foi possível ler {}: {source}", path.display());
            return exit_code::IO_ERROR;
        }
        Err(img2svg::Error::UnsupportedFormat { path, format }) => {
            match format {
                Some(format) => {
                    eprintln!("erro: {}: formato não suportado ({format})", path.display())
                }
                None => eprintln!("erro: {}: formato não reconhecido", path.display()),
            }
            return exit_code::LIBRARY_ERROR;
        }
        Err(img2svg::Error::InvalidOptions(message)) => {
            eprintln!("erro: opções inválidas: {message}");
            return exit_code::LIBRARY_ERROR;
        }
        Err(img2svg::Error::InvalidImage(message)) => {
            eprintln!("erro: imagem inválida: {message}");
            return exit_code::LIBRARY_ERROR;
        }
        Err(img2svg::Error::NotImplemented(what)) => {
            eprintln!("erro: funcionalidade ainda não implementada: {what}");
            eprintln!("nota: a fundação 0.1.0 define a API e o CLI; o pipeline de vetorização vem na próxima etapa.");
            return exit_code::LIBRARY_ERROR;
        }
    };

    if cli.stdout {
        let mut stdout = io::stdout().lock();
        if let Err(error) = write!(stdout, "{}", document.as_str()) {
            eprintln!("erro: falha ao escrever em stdout: {error}");
            return exit_code::IO_ERROR;
        }
        return exit_code::SUCCESS;
    }

    let output = cli.output.clone().unwrap_or_else(|| {
        let mut path = cli.input.clone();
        path.set_extension("svg");
        path.to_path_buf()
    });

    info(
        cli.quiet,
        &format!("img2svg: {} -> {}", cli.input.display(), output.display()),
    );

    match fs::write(&output, document.as_str()) {
        Ok(()) => exit_code::SUCCESS,
        Err(error) => {
            eprintln!(
                "erro: não foi possível escrever {}: {error}",
                output.display()
            );
            exit_code::IO_ERROR
        }
    }
}

// Mantido para futuras validações via clap (ex.: range de --alpha-threshold).
#[allow(dead_code)]
fn _preset_values() -> PossibleValuesParser {
    PossibleValuesParser::new(["balanced", "smooth", "detail"])
}
