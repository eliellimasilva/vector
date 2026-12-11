//! Testes ponta a ponta: geram imagens raster reais, passam por
//! [`img2svg::trace`] e inspecionam o SVG resultante.

#![cfg(feature = "raster")]

use std::path::PathBuf;

use img2svg::{trace, VectorizeOptions, VectorizePreset};

fn temp_png(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("vector-e2e-{}-{}.png", std::process::id(), name));
    path
}

fn circle_image(size: u32, radius: f64, color: [u8; 4]) -> image::RgbaImage {
    let mut image = image::RgbaImage::new(size, size);
    let center = size as f64 / 2.0;
    for y in 0..size {
        for x in 0..size {
            let dx = x as f64 + 0.5 - center;
            let dy = y as f64 + 0.5 - center;
            if dx * dx + dy * dy <= radius * radius {
                image.put_pixel(x, y, image::Rgba(color));
            }
        }
    }
    image
}

#[test]
fn circle_png_becomes_compact_svg() {
    let path = temp_png("circle");
    circle_image(96, 40.0, [220, 40, 40, 255])
        .save(&path)
        .expect("salvar o PNG de teste");

    let svg = trace(&path, &VectorizeOptions::default()).expect("vetorizar o círculo");
    let text = svg.as_str();
    let _ = std::fs::remove_file(&path);

    assert!(text.starts_with("<?xml"));
    assert!(text.contains("viewBox=\"0 0 96 96\""));
    assert!(text.contains("fill-rule=\"evenodd\""));
    // Um círculo preenchido: um único subpath fechado.
    assert_eq!(text.matches('M').count(), 1);
    assert!(text.contains('C') || text.contains('A'), "curvas esperadas");
    // Budget de tamanho: o círculo não deve virar um monstro de milhares
    // de nós.
    assert!(
        text.len() < 4_000,
        "SVG do círculo ficou grande demais: {} bytes",
        text.len()
    );
}

#[test]
fn trace_is_deterministic_and_preserves_color() {
    let path = temp_png("determinism");
    circle_image(64, 24.0, [10, 120, 200, 255])
        .save(&path)
        .expect("salvar o PNG de teste");

    let options = VectorizeOptions::with_preset(VectorizePreset::Balanced);
    let first = trace(&path, &options).expect("primeira vetorização");
    let second = trace(&path, &options).expect("segunda vetorização");
    let _ = std::fs::remove_file(&path);

    assert_eq!(first.as_str(), second.as_str());
    assert!(first.as_str().contains("#0a78c8"));
}

#[test]
fn missing_file_is_an_io_error() {
    let error = trace(
        std::path::Path::new("nao-existe-mesmo.png"),
        &VectorizeOptions::default(),
    )
    .expect_err("arquivo ausente deve falhar");
    assert!(matches!(error, img2svg::Error::Io { .. }));
}
