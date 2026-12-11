//! Representação de uma imagem raster em memória.
//!
//! O pipeline nunca depende do tipo `DynamicImage` do crate `image`: a
//! decodificação converte tudo para RGBA8 neste tipo simples, de modo que os
//! estágios seguintes (segmentação, contorno, curva) sejam puros e testáveis
//! sem arquivos.

use std::path::Path;

use crate::Error;

/// Imagem RGBA8 imutável, na ordem de linhas de cima para baixo.
///
/// É o formato de entrada de [`crate::trace_pixels`]. Consumidores que já
/// decodificaram uma imagem (aplicações desktop/web, serviços) montam este
/// valor e chamam a biblioteca sem tocar em disco.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RasterImage {
    width: u32,
    height: u32,
    pixels: Vec<[u8; 4]>,
}

impl RasterImage {
    /// Cria a imagem a partir de pixels RGBA8 (linha a linha).
    ///
    /// `pixels` precisa ter exatamente `width * height` elementos; dimensões
    /// zero ou quantidade incompatível geram [`Error::InvalidImage`].
    pub fn new(width: u32, height: u32, pixels: Vec<[u8; 4]>) -> Result<Self, Error> {
        if width == 0 || height == 0 {
            return Err(Error::InvalidImage(
                "dimensões da imagem devem ser maiores que zero".to_string(),
            ));
        }
        let expected = width as usize * height as usize;
        if pixels.len() != expected {
            return Err(Error::InvalidImage(format!(
                "esperava {expected} pixels para {width}x{height}, recebeu {}",
                pixels.len()
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Cria a imagem a partir de um buffer RGBA8 contínuo (4 bytes por pixel).
    pub fn from_rgba8(width: u32, height: u32, data: &[u8]) -> Result<Self, Error> {
        let expected = width as usize * height as usize * 4;
        if data.len() != expected {
            return Err(Error::InvalidImage(format!(
                "esperava {expected} bytes RGBA8 para {width}x{height}, recebeu {}",
                data.len()
            )));
        }
        let (chunks, remainder) = data.as_chunks::<4>();
        debug_assert!(remainder.is_empty(), "tamanho RGBA8 já validado acima");
        let pixels = chunks.to_vec();
        Self::new(width, height, pixels)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Pixels RGBA8 em ordem de linhas.
    pub fn pixels(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    /// Pixel em `(x, y)`, ou `None` fora dos limites.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(self.pixels[y as usize * self.width as usize + x as usize])
    }

    /// `true` se algum pixel é parcial ou totalmente transparente.
    ///
    /// Distingue uma imagem com canal alfa "de verdade" (logo recortado,
    /// ícone) de uma imagem opaca (foto, scan), que precisa de outro
    /// critério para separar forma e fundo.
    pub(crate) fn has_alpha(&self) -> bool {
        self.pixels.iter().any(|pixel| pixel[3] < 255)
    }

    /// Decodifica um arquivo raster (PNG/JPEG/WebP/BMP) em RGBA8.
    #[cfg(feature = "raster")]
    pub(crate) fn load(path: &Path) -> Result<Self, Error> {
        let reader = image::ImageReader::open(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let reader = reader.with_guessed_format().map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let decoded = reader.decode().map_err(|error| match error {
            image::ImageError::IoError(source) => Error::Io {
                path: path.to_path_buf(),
                source,
            },
            other => Error::UnsupportedFormat {
                path: path.to_path_buf(),
                format: Some(other.to_string()),
            },
        })?;

        let rgba = decoded.to_rgba8();
        let (width, height) = rgba.dimensions();
        let pixels = rgba.pixels().map(|pixel| pixel.0).collect();
        Self::new(width, height, pixels)
    }
}

/// Luminância perceptual (Rec. 709) de uma cor RGB.
pub(crate) fn luminance(rgb: [u8; 3]) -> f32 {
    let r = f32::from(rgb[0]);
    let g = f32::from(rgb[1]);
    let b = f32::from(rgb[2]);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_inconsistent_dimensions() {
        assert!(matches!(
            RasterImage::new(2, 2, vec![[0, 0, 0, 255]; 3]),
            Err(Error::InvalidImage(_))
        ));
        assert!(matches!(
            RasterImage::new(0, 2, Vec::new()),
            Err(Error::InvalidImage(_))
        ));
    }

    #[test]
    fn builds_from_rgba_buffer_and_reads_pixels() {
        let image =
            RasterImage::from_rgba8(2, 1, &[1, 2, 3, 4, 5, 6, 7, 8]).expect("imagem válida");
        assert_eq!(image.pixel(0, 0), Some([1, 2, 3, 4]));
        assert_eq!(image.pixel(1, 0), Some([5, 6, 7, 8]));
        assert_eq!(image.pixel(2, 0), None);
        assert!(image.has_alpha());
    }
}
