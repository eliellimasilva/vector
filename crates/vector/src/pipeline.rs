//! Orquestração do pipeline de vetorização.
//!
//! ```text
//! RasterImage -> segment (camadas de cor) -> contour (por camada)
//!             -> curve (simplificação + cúbicas) -> optimize -> svg
//! ```
//!
//! Cada camada vira um conjunto de subpaths fechados, preenchidos com a cor
//! média daquela região e combinados pela regra `evenodd` (buracos
//! funcionam sem tratamento especial).

use crate::contour;
use crate::curve;
use crate::optimize;
use crate::raster::RasterImage;
use crate::segment;
use crate::svg::{self, Shape};
use crate::{SvgDocument, VectorizeOptions};

/// Executa o pipeline sobre uma imagem já decodificada.
pub(crate) fn vectorize(image: &RasterImage, options: &VectorizeOptions) -> SvgDocument {
    let segmentation = segment::segment(image, options);
    let width = segmentation.width();
    let height = segmentation.height();
    let tolerance = f64::from(options.tolerance);

    let mut shapes = Vec::new();
    for label in 1..=segmentation.layer_count() as u16 {
        let mask = segmentation.mask(label);
        let contours = contour::extract(
            width,
            height,
            |x, y| {
                x >= 0
                    && y >= 0
                    && x < i64::from(width)
                    && y < i64::from(height)
                    && mask[y as usize * width as usize + x as usize]
            },
            0.0,
        );

        let mut subpaths = Vec::with_capacity(contours.len());
        for contour in &contours {
            let mut subpath = curve::fit_closed(&contour.points, tolerance, options.smoothing);
            optimize::cleanup(&mut subpath);
            if !subpath.segments.is_empty() {
                subpaths.push(subpath);
            }
        }

        if !subpaths.is_empty() {
            shapes.push(Shape {
                fill: segmentation.paint(label),
                subpaths,
            });
        }
    }

    svg::write_svg(width, height, segmentation.background(), &shapes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixels: Vec<[u8; 4]>) -> RasterImage {
        RasterImage::new(width, height, pixels).expect("imagem de teste válida")
    }

    /// Imagem transparente com um retângulo opaco.
    fn rectangle(width: u32, height: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> RasterImage {
        let mut pixels = vec![[0u8, 0, 0, 0]; (width * height) as usize];
        for y in y0..y1 {
            for x in x0..x1 {
                pixels[y as usize * width as usize + x as usize] = [10, 20, 30, 255];
            }
        }
        image(width, height, pixels)
    }

    #[test]
    fn empty_image_produces_valid_svg_without_path() {
        let svg = vectorize(
            &image(2, 2, vec![[0, 0, 0, 0]; 4]),
            &VectorizeOptions::default(),
        );
        assert!(svg.as_str().contains("viewBox=\"0 0 2 2\""));
        assert!(!svg.as_str().contains("<path"));
    }

    #[test]
    fn rectangle_becomes_a_path_with_its_color() {
        let svg = vectorize(&rectangle(8, 8, 2, 2, 6, 6), &VectorizeOptions::default());
        let text = svg.as_str();
        assert!(text.contains("fill=\"#0a141e\""));
        assert!(text.contains("<path"));
        assert!(text.contains('Z'));
    }

    #[test]
    fn rectangle_path_is_compact() {
        let svg = vectorize(&rectangle(8, 8, 2, 2, 6, 6), &VectorizeOptions::default());
        assert!(svg.as_str().contains("d=\"M2 2H6V6H2Z\""));
    }

    #[test]
    fn output_is_deterministic() {
        let image = rectangle(16, 12, 3, 2, 13, 10);
        let options = VectorizeOptions::default();
        let first = vectorize(&image, &options);
        let second = vectorize(&image, &options);
        assert_eq!(first.as_str(), second.as_str());
    }

    #[test]
    fn noise_is_removed_by_default_but_kept_when_disabled() {
        let mut pixels = vec![[0u8, 0, 0, 0]; 64];
        // Ilha de 1 pixel (ruído) sobre fundo transparente.
        pixels[0] = [0, 0, 0, 255];
        let image = image(8, 8, pixels);

        let cleaned = vectorize(&image, &VectorizeOptions::default());
        assert!(!cleaned.as_str().contains("<path"));

        let keep_noise = VectorizeOptions {
            remove_noise: false,
            ..VectorizeOptions::default()
        };
        let kept = vectorize(&image, &keep_noise);
        assert!(kept.as_str().contains("<path"));
    }

    #[test]
    fn opaque_background_and_holes_are_preserved() {
        // Fundo branco com um anel preto: o fundo vira `<rect>` e o buraco
        // precisa ficar no mesmo `<path>` do anel para o `evenodd` anulá-lo.
        let mut pixels = vec![[255u8, 255, 255, 255]; 40 * 40];
        for y in 0..40u32 {
            for x in 0..40u32 {
                let dx = x as f64 - 20.0;
                let dy = y as f64 - 20.0;
                let distance = (dx * dx + dy * dy).sqrt();
                if (8.0..=14.0).contains(&distance) {
                    pixels[(y * 40 + x) as usize] = [0, 0, 0, 255];
                }
            }
        }
        let svg = vectorize(&image(40, 40, pixels), &VectorizeOptions::default());
        let text = svg.as_str();
        assert!(text.contains("<rect width=\"40\" height=\"40\" fill=\"#ffffff\"/>"));
        assert_eq!(text.matches("<path").count(), 1);
        assert_eq!(text.matches('M').count(), 2, "anel + buraco no mesmo path");
    }

    #[test]
    fn two_colors_produce_two_groups() {
        // Fundo transparente com dois blocos opacos de cores diferentes.
        let mut pixels = vec![[0u8, 0, 0, 0]; 32];
        for y in 0..4 {
            for x in 0..4 {
                pixels[y * 8 + x] = [200, 30, 30, 255];
                pixels[y * 8 + x + 4] = [30, 60, 220, 255];
            }
        }
        let svg = vectorize(&image(8, 4, pixels), &VectorizeOptions::default());
        assert_eq!(svg.as_str().matches("<g ").count(), 2);
    }
}
