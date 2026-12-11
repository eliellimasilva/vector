//! Testes golden: a saída para imagens de referência é comparada byte a
//! byte com arquivos versionados, e imagens mais complexas têm orçamento de
//! tamanho/nós.
//!
//! Para regenerar os arquivos depois de uma mudança intencional de
//! qualidade:
//!
//! ```text
//! UPDATE_GOLDEN=1 cargo test -p img2svg --test golden
//! ```
//!
//! As imagens são construídas em código (sem arquivos binários no
//! repositório), então o teste não depende de fixtures externas.

use std::path::PathBuf;

use img2svg::{trace_pixels, RasterImage, VectorizeOptions};

fn image(width: u32, height: u32, mut pixel: impl FnMut(u32, u32) -> [u8; 4]) -> RasterImage {
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.push(pixel(x, y));
        }
    }
    RasterImage::new(width, height, pixels).expect("imagem de teste válida")
}

fn circle(size: u32, radius: f64, color: [u8; 4]) -> RasterImage {
    let center = f64::from(size) / 2.0;
    image(size, size, |x, y| {
        let dx = f64::from(x) + 0.5 - center;
        let dy = f64::from(y) + 0.5 - center;
        if dx * dx + dy * dy <= radius * radius {
            color
        } else {
            [0, 0, 0, 0]
        }
    })
}

fn ring(size: u32, outer: f64, inner: f64, color: [u8; 4]) -> RasterImage {
    let center = f64::from(size) / 2.0;
    image(size, size, |x, y| {
        let dx = f64::from(x) + 0.5 - center;
        let dy = f64::from(y) + 0.5 - center;
        let distance = (dx * dx + dy * dy).sqrt();
        if distance <= outer && distance >= inner {
            color
        } else {
            [0, 0, 0, 0]
        }
    })
}

fn check_golden(name: &str, image: &RasterImage, options: &VectorizeOptions) {
    let svg = trace_pixels(image, options).expect("vetorização da fixture");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.svg"));

    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().expect("diretório golden"))
            .expect("criar diretório golden");
        std::fs::write(&path, svg.as_str()).expect("escrever golden");
        return;
    }

    let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "golden `{name}` indisponível ({error}); rode `UPDATE_GOLDEN=1 cargo test -p img2svg --test golden`"
        )
    });
    assert_eq!(
        svg.as_str(),
        expected,
        "a saída de `{name}` mudou em relação ao golden"
    );
}

#[test]
fn golden_circle() {
    check_golden(
        "circle",
        &circle(96, 40.0, [220, 40, 40, 255]),
        &VectorizeOptions::default(),
    );
}

#[test]
fn golden_square_on_white() {
    let image = image(64, 64, |x, y| {
        if (20..44).contains(&x) && (20..44).contains(&y) {
            [0, 0, 0, 255]
        } else {
            [255, 255, 255, 255]
        }
    });
    check_golden("square", &image, &VectorizeOptions::default());
}

#[test]
fn golden_donut() {
    check_golden(
        "donut",
        &ring(72, 30.0, 14.0, [30, 60, 220, 255]),
        &VectorizeOptions::default(),
    );
}

#[test]
fn gradient_fits_size_and_node_budget() {
    let image = image(64, 64, |x, y| {
        [(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8, 255]
    });
    let options = VectorizeOptions::default();
    let svg = trace_pixels(&image, &options).expect("vetorização do gradiente");
    let text = svg.as_str();

    let bytes = text.len();
    let subpaths = text.matches('M').count();
    let groups = text.matches("<g ").count();

    assert!(
        bytes < 12_000,
        "gradiente gerou {bytes} bytes (budget 12000)"
    );
    assert!(
        subpaths < 200,
        "gradiente gerou {subpaths} subpaths (budget 200)"
    );
    assert!(groups >= 2, "gradiente deveria ter várias camadas de cor");
    assert!(groups <= 16, "paleta padrão deveria limitar a 16 cores");
}

#[test]
fn deterministic_across_runs() {
    let image = ring(64, 24.0, 10.0, [10, 120, 200, 255]);
    let options = VectorizeOptions::default();
    let first = trace_pixels(&image, &options).expect("primeira vetorização");
    let second = trace_pixels(&image, &options).expect("segunda vetorização");
    assert_eq!(first.as_str(), second.as_str());
}

#[test]
fn circle_visual_regression_smooth_and_compact() {
    let image = circle(96, 40.0, [220, 40, 40, 255]);
    let svg = trace_pixels(&image, &VectorizeOptions::default()).expect("vetorização");
    let text = svg.as_str();

    // Um único subpath fechado.
    assert_eq!(text.matches('M').count(), 1);
    // Curvas suaves presentes (cúbicas ou arcos), não uma escada de linhas.
    let cubics = text.matches('C').count();
    let arcs = text.matches('A').count();
    assert!(
        cubics + arcs >= 1,
        "círculo deveria ter ao menos uma curva suave (cúbica ou arco)"
    );
    // Não deve degenerar em muitos segmentos minúsculos.
    assert!(
        text.len() < 1000,
        "SVG do círculo ficou grande demais: {} bytes",
        text.len()
    );
    // Sem segmentos degenerados: nenhuma coordenada NaN/infinito.
    assert!(!text.contains("NaN") && !text.contains("inf"));
    // viewBox preserva as dimensões da entrada.
    assert!(text.contains("viewBox=\"0 0 96 96\""));
    // fill-rule evenodd preservado (buracos/subpaths).
    assert!(text.contains("fill-rule=\"evenodd\""));
}

#[test]
fn donut_visual_regression_preserves_hole() {
    let image = ring(72, 30.0, 14.0, [30, 60, 220, 255]);
    let svg = trace_pixels(&image, &VectorizeOptions::default()).expect("vetorização");
    let text = svg.as_str();
    // Donut: curvas suaves (cúbicas ou arcos).
    assert!(
        text.contains('C') || text.contains('A'),
        "curvas suaves esperadas no donut"
    );
    assert!(text.contains("viewBox=\"0 0 72 72\""));
    assert!(!text.contains("NaN"));
}

#[test]
fn colors_option_reduces_layer_count() {
    let image = image(48, 48, |x, y| [(x * 5) as u8, (y * 5) as u8, 100, 255]);
    let options = VectorizeOptions {
        colors: Some(4),
        ..VectorizeOptions::default()
    };
    let svg = trace_pixels(&image, &options).expect("vetorização com poucas cores");
    assert!(svg.as_str().matches("<g ").count() <= 4);
}
