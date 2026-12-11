//! Primeiro estágio do pipeline: transformar pixels em camadas de cor.
//!
//! A segmentação responde duas perguntas: quais pixels pertencem à imagem
//! (opacidade ou diferença do fundo) e a qual cor da paleta cada um pertence.
//! O resultado é um mapa de rótulos e uma cor de pintura por rótulo.
//!
//! - Imagens com transparência usam o alfa (`alpha_threshold`) como critério
//!   de visibilidade.
//! - Imagens opacas usam a cor dominante da borda como fundo; pixels
//!   suficientemente diferentes dela fazem parte da imagem. Sem cor de fundo
//!   dominante, usa-se luminância (clássico "tinta sobre papel").
//!
//! A paleta vem da feature de cor (k-means em OKLab), limitada por
//! `colors`/preset. Regiões menores que o limite de ruído são absorvidas
//! pelo vizinho majoritário — o equivalente a decidir o destino do speckle
//! durante a segmentação, não depois.

use std::collections::HashMap;

use crate::color;
use crate::raster::{luminance, RasterImage};
use crate::VectorizeOptions;

/// Diferença mínima (por canal, 0–255) para considerar que um pixel tem a
/// cor do fundo ou de uma forma.
const COLOR_DISTANCE: u8 = 32;

/// Fração da imagem que uma região precisa ocupar para não ser tratada
/// como ruído: 1/16384 (~0,006%). Em 1024×1024 isso equivale a 64 pixels.
const SPECKLE_AREA_DIVISOR: u64 = 16_384;

/// Piso absoluto da área mínima de uma região.
const MIN_SPECKLE_AREA: u64 = 2;

/// Limite de passes da limpeza de regiões pequenas. Absorver uma região
/// pequena em outra que também será absorvida pode "ressuscitar" a
/// primeira, por isso o passe se repete até estabilizar.
const MAX_CLEANUP_PASSES: usize = 32;

/// Segmentação pronta para o tracing.
#[derive(Debug, Clone)]
pub(crate) struct Segmentation {
    width: u32,
    height: u32,
    /// Índice da camada + 1 por pixel; 0 = sem camada (transparente/fundo).
    labels: Vec<u16>,
    /// Cor de pintura de cada camada, na ordem 1..=layer_count.
    paint: Vec<[u8; 3]>,
    /// Cor de fundo a pintar atrás das camadas (entrada opaca com fundo
    /// dominante). `None` deixa o SVG transparente.
    background: Option<[u8; 3]>,
}

impl Segmentation {
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    /// Número de camadas (todas não vazias).
    pub(crate) fn layer_count(&self) -> usize {
        self.paint.len()
    }

    pub(crate) fn paint(&self, label: u16) -> [u8; 3] {
        self.paint[usize::from(label) - 1]
    }

    /// Cor de fundo da imagem, quando detectada.
    pub(crate) fn background(&self) -> Option<[u8; 3]> {
        self.background
    }

    /// Máscara de uma camada, no mesmo tamanho da imagem.
    pub(crate) fn mask(&self, label: u16) -> Vec<bool> {
        self.labels.iter().map(|&value| value == label).collect()
    }
}

/// Segmenta a imagem em camadas de cor.
pub(crate) fn segment(image: &RasterImage, options: &VectorizeOptions) -> Segmentation {
    let width = image.width();
    let height = image.height();
    let total = width as usize * height as usize;
    let pixels = image.pixels();
    let has_alpha = image.has_alpha();
    let invert = options.invert;

    // Cor processada (com inversão aplicada) e alfa efetivo.
    let mut rgb = vec![[0u8; 3]; total];
    let mut alpha = vec![255u8; total];
    for (index, pixel) in pixels.iter().enumerate() {
        rgb[index] = if invert && !has_alpha {
            [255 - pixel[0], 255 - pixel[1], 255 - pixel[2]]
        } else {
            [pixel[0], pixel[1], pixel[2]]
        };
        if has_alpha {
            alpha[index] = if invert { 255 - pixel[3] } else { pixel[3] };
        }
    }

    let background = if has_alpha {
        None
    } else {
        dominant_border_color(&rgb, width, height)
    };
    // Sem cor de fundo dominante (borda heterogênea), decide a polaridade
    // pela luminância média da borda: fundo escuro vira "tinta clara" e
    // vice-versa. Isso evita que uma imagem de fundo escuro seja tratada
    // inteira como primeiro plano pelo heurístico de luminância.
    let bright_ink = match background {
        Some(_) => true,
        None => !has_alpha && mean_border_luminance(&rgb, width, height) < 64.0,
    };

    let mut visible = vec![false; total];
    for y in 0..height {
        for x in 0..width {
            let index = y as usize * width as usize + x as usize;
            visible[index] = if has_alpha {
                f32::from(alpha[index]) / 255.0 >= options.alpha_threshold
            } else {
                match background {
                    Some(background) => {
                        max_channel_distance(rgb[index], background) > COLOR_DISTANCE
                    }
                    None if bright_ink => luminance(rgb[index]) > 128.0,
                    None => luminance(rgb[index]) < 128.0,
                }
            };
        }
    }

    // Um filtro de mediana 3×3 remove roupa de JPEG e serrilhado de
    // anti-aliasing sem borrar bordas fortes como um blur gaussiano faria.
    // Isso mantém os limites entre bandas de gradiente contínuos, que é o
    // que evita milhares de fragmentos minúsculos no resultado.
    // Filtros espaciais só fazem sentido em imagens reais; em miniaturas
    // (testes, ícones minúsculos) eles apagariam as próprias formas.
    let denoise = options.remove_noise && width.min(height) >= 32;
    let filtered = if denoise {
        despeckle3(&rgb, width, height)
    } else {
        rgb.clone()
    };

    // A paleta vem dos pixels "de miolo" quando existem: uma borda
    // anti-aliased tem 2–4 px de tons intermediários entre a forma e o fundo,
    // e deixar esses tons entrarem na paleta gasta cores que deveriam
    // descrever os preenchimentos sólidos — o resultado ganha franjas claras e
    // pontilhado ao redor das formas. Os pixels descartados aqui não somem do
    // desenho: só deixam de influenciar a paleta e são atribuídos à cor
    // vizinha mais próxima.
    let core = if denoise {
        Some(core_mask(&filtered, &visible, width, height))
    } else {
        None
    };
    let palette_histogram = match core.as_deref() {
        Some(core) if core.iter().any(|&is_core| is_core) => histogram(&filtered, core),
        _ => histogram(&filtered, &visible),
    };
    let max_colors = options.max_colors();
    let mut palette = color::quantize(&palette_histogram, max_colors);
    color::sort_palette(&mut palette);

    let palette_lab: Vec<[f32; 3]> = palette
        .iter()
        .map(|color| color::srgb_to_oklab(*color))
        .collect();
    let mut labels = vec![0u16; total];
    if !palette.is_empty() {
        for index in 0..total {
            if !visible[index] {
                continue;
            }
            let lab = color::srgb_to_oklab(filtered[index]);
            labels[index] = color::nearest(lab, &palette_lab) as u16 + 1;
        }
    }

    if options.remove_noise {
        // Suaviza a máscara espacialmente antes de absorver regiões: o
        // limiar de visibilidade sobre um gradiente suave (glow, sombra)
        // produz dentes de alguns pixels na silhueta que nenhuma
        // simplificação de contorno consegue remover sem desviar da forma.
        let radius = if width.min(height) >= 32 { 1 } else { 0 };
        if radius > 0 {
            mode_filter(&mut labels, width, height, radius);
        }
        cleanup_small_regions(&mut labels, width, height, min_speckle_area(width, height));
    }

    // A cor de cada camada também é medida nos pixels de miolo: a franja
    // clara deixaria um azul ou amarelo lavado, principalmente em formas
    // pequenas, onde ela representa boa parte dos pixels.
    finish(
        width,
        height,
        labels,
        &rgb,
        palette.len(),
        background,
        core.as_deref(),
    )
}

/// Pixels de miolo: visíveis com toda a vizinhança de raio 2 visível e
/// parecida com o pixel central.
///
/// A erosão tira da amostra de cores a franja de anti-aliasing (tipicamente
/// 2–4 px): ela é visível, mas não é parecida com o miolo, então os tons
/// intermediários ficam de fora. A geometria não muda: a máscara de desenho
/// continua usando todos os pixels visíveis.
fn core_mask(rgb: &[[u8; 3]], visible: &[bool], width: u32, height: u32) -> Vec<bool> {
    const RADIUS: i64 = 2;
    const TOLERANCE: u8 = 24;
    let w = width as i64;
    let h = height as i64;
    let mut core = vec![false; visible.len()];
    for y in 0..h {
        for x in 0..w {
            let index = y as usize * width as usize + x as usize;
            if !visible[index] {
                continue;
            }
            let center = rgb[index];
            let mut uniform = true;
            'window: for dy in -RADIUS..=RADIUS {
                for dx in -RADIUS..=RADIUS {
                    let sx = (x + dx).clamp(0, w - 1) as usize;
                    let sy = (y + dy).clamp(0, h - 1) as usize;
                    let neighbor = sy * width as usize + sx;
                    if !visible[neighbor] || max_channel_distance(rgb[neighbor], center) > TOLERANCE
                    {
                        uniform = false;
                        break 'window;
                    }
                }
            }
            core[index] = uniform;
        }
    }
    core
}

/// Remove pixels isolados (ruído de JPEG/AA) sem corroer cantos nem
/// linhas finas.
///
/// Um pixel só é substituído pela mediana 3×3 quando tem menos de dois
/// vizinhos de cor parecida. Uma mediana aplicada a todos os pixels
/// arredondaria quinas (um canto de 90° tem 5 vizinhos de outra cor) —
/// inaceitável em logos.
fn despeckle3(rgb: &[[u8; 3]], width: u32, height: u32) -> Vec<[u8; 3]> {
    let w = width as i64;
    let h = height as i64;
    let mut out = vec![[0u8; 3]; rgb.len()];
    for y in 0..h {
        for x in 0..w {
            let center = rgb[y as usize * width as usize + x as usize];
            let mut window = [[0u8; 9]; 3];
            let mut count = 0usize;
            let mut similar = 0usize;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let sx = (x + dx).clamp(0, w - 1) as usize;
                    let sy = (y + dy).clamp(0, h - 1) as usize;
                    let color = rgb[sy * width as usize + sx];
                    if (dx != 0 || dy != 0) && max_channel_distance(color, center) <= 24 {
                        similar += 1;
                    }
                    for channel in 0..3 {
                        window[channel][count] = color[channel];
                    }
                    count += 1;
                }
            }
            out[y as usize * width as usize + x as usize] = if similar >= 2 {
                center
            } else {
                let mut color = [0u8; 3];
                for channel in 0..3 {
                    color[channel] = median9(&mut window[channel]);
                }
                color
            };
        }
    }
    out
}

/// Mediana de nove valores em ordem arbitrária (ordenação por inserção).
fn median9(values: &mut [u8; 9]) -> u8 {
    for i in 1..values.len() {
        let value = values[i];
        let mut j = i;
        while j > 0 && values[j - 1] > value {
            values[j] = values[j - 1];
            j -= 1;
        }
        values[j] = value;
    }
    values[4]
}

/// Agrupa pixels visíveis em um histograma de cores (bin de 5 bits/canal).
///
/// A cor de cada bin é a média real dos pixels que caíram nele, o que evita
/// bandas artificiais. A ordem dos bins é fixa, então o histograma é
/// determinístico.
fn histogram(rgb: &[[u8; 3]], visible: &[bool]) -> Vec<([u8; 3], u64)> {
    let mut bins: Vec<Option<([u64; 3], u64)>> = vec![None; 32 * 32 * 32];
    for (index, &is_visible) in visible.iter().enumerate() {
        if !is_visible {
            continue;
        }
        let color = rgb[index];
        let bin = (usize::from(color[0]) >> 3) << 10
            | (usize::from(color[1]) >> 3) << 5
            | (usize::from(color[2]) >> 3);
        let entry = bins[bin].get_or_insert(([0; 3], 0));
        entry.0[0] += u64::from(color[0]);
        entry.0[1] += u64::from(color[1]);
        entry.0[2] += u64::from(color[2]);
        entry.1 += 1;
    }

    bins.into_iter()
        .flatten()
        .map(|(sums, count)| {
            let color = [
                ((sums[0] + count / 2) / count) as u8,
                ((sums[1] + count / 2) / count) as u8,
                ((sums[2] + count / 2) / count) as u8,
            ];
            (color, count)
        })
        .collect()
}

/// Cor dominante na borda da imagem, usada como referência de fundo.
///
/// Devolve `None` quando não existe uma cor claramente dominante (borda com
/// muitas cores), caso em que o chamador usa luminância.
fn dominant_border_color(rgb: &[[u8; 3]], width: u32, height: u32) -> Option<[u8; 3]> {
    // Agrupa as cores da borda em bins de 5 bits por canal. Comparar RGB
    // exato falha em JPEG/AA, onde o "mesmo" fundo chega com dezenas de
    // valores ligeiramente diferentes (e o fundo acabava não sendo
    // detectado). O bin guarda a soma real para devolver uma cor fiel.
    let mut counts: HashMap<u32, (usize, [u64; 3])> = HashMap::new();
    let mut visit = |x: u32, y: u32| {
        let color = rgb[y as usize * width as usize + x as usize];
        let key = (u32::from(color[0]) >> 3) << 10
            | (u32::from(color[1]) >> 3) << 5
            | (u32::from(color[2]) >> 3);
        let entry = counts.entry(key).or_insert((0, [0; 3]));
        entry.0 += 1;
        for (sum, channel) in entry.1.iter_mut().zip(color) {
            *sum += u64::from(channel);
        }
    };

    for x in 0..width {
        visit(x, 0);
        if height > 1 {
            visit(x, height - 1);
        }
    }
    for y in 1..height.saturating_sub(1) {
        visit(0, y);
        if width > 1 {
            visit(width - 1, y);
        }
    }

    let border_len = counts.values().map(|(count, _)| count).sum::<usize>();
    let (&best_key, &(best_count, sums)) = counts
        .iter()
        .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then_with(|| a.0.cmp(b.0)))?;
    let _ = best_key;

    // Só usamos cor de fundo quando ela domina a borda; caso contrário o
    // critério não distingue fundo de forma e caímos para luminância.
    if best_count * 2 <= border_len {
        return None;
    }
    let count = best_count as u64;
    Some([
        ((sums[0] + count / 2) / count) as u8,
        ((sums[1] + count / 2) / count) as u8,
        ((sums[2] + count / 2) / count) as u8,
    ])
}

/// Luminância média da borda da imagem.
fn mean_border_luminance(rgb: &[[u8; 3]], width: u32, height: u32) -> f64 {
    let mut sum = 0.0f64;
    let mut count = 0u64;
    let mut visit = |x: u32, y: u32| {
        sum += f64::from(luminance(rgb[y as usize * width as usize + x as usize]));
        count += 1;
    };
    for x in 0..width {
        visit(x, 0);
        if height > 1 {
            visit(x, height - 1);
        }
    }
    for y in 1..height.saturating_sub(1) {
        visit(0, y);
        if width > 1 {
            visit(width - 1, y);
        }
    }
    if count == 0 {
        return 255.0;
    }
    sum / count as f64
}

fn max_channel_distance(a: [u8; 3], b: [u8; 3]) -> u8 {
    (0..3)
        .map(|channel| a[channel].abs_diff(b[channel]))
        .max()
        .unwrap_or(0)
}

/// Componente conectado (4-vizinhos) de um rótulo.
struct Region {
    label: u16,
    pixels: Vec<usize>,
}

/// Absorve regiões menores que `min_area` no rótulo vizinho majoritário.
///
/// Repete até estabilizar (ou até [`MAX_CLEANUP_PASSES`]), porque absorver
/// uma região pode encolher outra. Empates são resolvidos pelo menor rótulo,
/// o que mantém o resultado determinístico.
fn cleanup_small_regions(labels: &mut [u16], width: u32, height: u32, min_area: u64) {
    for _ in 0..MAX_CLEANUP_PASSES {
        let regions = connected_regions(labels, width, height, true);
        let mut changed = false;
        for region in regions {
            if region.pixels.len() as u64 >= min_area {
                continue;
            }
            let replacement = majority_neighbor(labels, width, height, &region);
            if replacement == region.label {
                continue;
            }
            for &index in &region.pixels {
                labels[index] = replacement;
            }
            changed = true;
        }
        if !changed {
            break;
        }
    }
}

/// Filtro de moda espacial: cada pixel recebe o rótulo mais frequente na
/// vizinhança `(2*radius+1)²`. Empates ficam com o menor rótulo (o fundo
/// ganha de forma), o que mantém o resultado determinístico e evita que
/// formas cresçam para fora da silhueta.
fn mode_filter(labels: &mut [u16], width: u32, height: u32, radius: i64) {
    let w = width as i64;
    let h = height as i64;
    let mut counts = vec![0u32; 257];
    let mut touched = Vec::with_capacity(64);
    let mut out = labels.to_vec();

    for y in 0..h {
        for x in 0..w {
            touched.clear();
            for dy in -radius..=radius {
                let sy = (y + dy).clamp(0, h - 1) as usize;
                for dx in -radius..=radius {
                    let sx = (x + dx).clamp(0, w - 1) as usize;
                    let label = labels[sy * width as usize + sx];
                    let slot = &mut counts[usize::from(label)];
                    if *slot == 0 {
                        touched.push(label);
                    }
                    *slot += 1;
                }
            }
            let mut best = 0u16;
            let mut best_count = 0u32;
            for &label in &touched {
                let count = counts[usize::from(label)];
                if count > best_count || (count == best_count && label < best) {
                    best = label;
                    best_count = count;
                }
            }
            for &label in &touched {
                counts[usize::from(label)] = 0;
            }
            // Só troca quando há maioria forte (≥ 2/3 da janela). Uma
            // maioria simples comeria cantos convexos e linhas finas —
            // exatamente o que um logo precisa preservar.
            let total = ((2 * radius + 1) * (2 * radius + 1)) as u32;
            let center = labels[y as usize * width as usize + x as usize];
            out[y as usize * width as usize + x as usize] = if best_count * 3 >= total * 2 {
                best
            } else {
                center
            };
        }
    }

    labels.copy_from_slice(&out);
}

/// Área mínima de uma região para deixar de ser ruído, proporcional ao
/// tamanho da imagem (com piso de [`MIN_SPECKLE_AREA`]).
fn min_speckle_area(width: u32, height: u32) -> u64 {
    (u64::from(width) * u64::from(height) / SPECKLE_AREA_DIVISOR).max(MIN_SPECKLE_AREA)
}

/// Regiões conectadas por rótulo. Com `skip_background`, ignora o rótulo 0.
fn connected_regions(
    labels: &[u16],
    width: u32,
    height: u32,
    skip_background: bool,
) -> Vec<Region> {
    let total = labels.len();
    let mut visited = vec![false; total];
    let mut regions = Vec::new();
    let mut stack = Vec::new();

    for start in 0..total {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        let label = labels[start];
        if skip_background && label == 0 {
            continue;
        }
        stack.clear();
        stack.push(start);
        let mut pixels = Vec::new();
        while let Some(index) = stack.pop() {
            pixels.push(index);
            let x = (index % width as usize) as i64;
            let y = (index / width as usize) as i64;
            for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                let nx = x + dx;
                let ny = y + dy;
                if nx < 0 || ny < 0 || nx >= i64::from(width) || ny >= i64::from(height) {
                    continue;
                }
                let neighbor = ny as usize * width as usize + nx as usize;
                if !visited[neighbor] && labels[neighbor] == label {
                    visited[neighbor] = true;
                    stack.push(neighbor);
                }
            }
        }
        regions.push(Region { label, pixels });
    }
    regions
}

/// Rótulo mais frequente entre os vizinhos (4-vizinhos) de uma região.
///
/// O rótulo 0 (fundo) também conta: um speckle sobre fundo transparente é
/// absorvido pelo fundo, e não vira uma forma.
fn majority_neighbor(labels: &[u16], width: u32, height: u32, region: &Region) -> u16 {
    let mut counts: HashMap<u16, u64> = HashMap::new();
    for &index in &region.pixels {
        let x = (index % width as usize) as i64;
        let y = (index / width as usize) as i64;
        for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
            let nx = x + dx;
            let ny = y + dy;
            if nx < 0 || ny < 0 || nx >= i64::from(width) || ny >= i64::from(height) {
                continue;
            }
            let neighbor = labels[ny as usize * width as usize + nx as usize];
            if neighbor == region.label {
                continue;
            }
            *counts.entry(neighbor).or_insert(0) += 1;
        }
    }

    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        .map(|(label, _)| label)
        .unwrap_or(region.label)
}

/// Compacta os rótulos (remove cores que sumiram) e calcula a cor de cada
/// camada a partir dos pixels originais.
fn finish(
    width: u32,
    height: u32,
    labels: Vec<u16>,
    rgb: &[[u8; 3]],
    palette_len: usize,
    background: Option<[u8; 3]>,
    core: Option<&[bool]>,
) -> Segmentation {
    // Conta pixels por rótulo e soma as cores. As somas preferem os pixels de
    // miolo; a soma de todos os pixels fica como reserva para rótulos que só
    // existem na borda.
    let mut counts = vec![0u64; palette_len + 1];
    let mut sums = vec![[0u64; 3]; palette_len + 1];
    let mut core_counts = vec![0u64; palette_len + 1];
    let mut core_sums = vec![[0u64; 3]; palette_len + 1];
    for (index, &label) in labels.iter().enumerate() {
        let label = usize::from(label);
        if label == 0 {
            continue;
        }
        counts[label] += 1;
        for channel in 0..3 {
            sums[label][channel] += u64::from(rgb[index][channel]);
        }
        if core.is_none_or(|mask| mask[index]) {
            core_counts[label] += 1;
            for channel in 0..3 {
                core_sums[label][channel] += u64::from(rgb[index][channel]);
            }
        }
    }

    // Renumera só as camadas que sobreviveram, preservando a ordem.
    let mut remap = vec![0u16; palette_len + 1];
    let mut paint = Vec::new();
    for label in 1..=palette_len {
        if counts[label] == 0 {
            continue;
        }
        remap[label] = paint.len() as u16 + 1;
        let (samples, channels) = if core_counts[label] > 0 {
            (core_counts[label], core_sums[label])
        } else {
            (counts[label], sums[label])
        };
        paint.push([
            ((channels[0] + samples / 2) / samples) as u8,
            ((channels[1] + samples / 2) / samples) as u8,
            ((channels[2] + samples / 2) / samples) as u8,
        ]);
    }

    let labels = labels
        .into_iter()
        .map(|label| remap[usize::from(label)])
        .collect();

    Segmentation {
        width,
        height,
        labels,
        paint,
        background,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32, pixels: Vec<[u8; 4]>) -> RasterImage {
        RasterImage::new(width, height, pixels).expect("imagem de teste válida")
    }

    type CellGroup<'a> = ([u8; 3], &'a [(u32, u32)]);

    fn opaque(width: u32, height: u32, colors: &[CellGroup<'_>]) -> RasterImage {
        let mut pixels = vec![[255u8, 255, 255, 255]; (width * height) as usize];
        for (color, cells) in colors {
            for &(x, y) in *cells {
                pixels[y as usize * width as usize + x as usize] =
                    [color[0], color[1], color[2], 255];
            }
        }
        image(width, height, pixels)
    }

    fn label_at(segmentation: &Segmentation, width: u32, x: u32, y: u32) -> u16 {
        segmentation.labels[y as usize * width as usize + x as usize]
    }

    #[test]
    fn alpha_keying_uses_alpha_threshold() {
        // Bloco opaco 2x2 à esquerda, resta transparente.
        let mut pixels = vec![[0u8, 0, 0, 0]; 8];
        pixels[0] = [255, 255, 255, 255];
        pixels[1] = [255, 255, 255, 255];
        pixels[4] = [255, 255, 255, 255];
        pixels[5] = [255, 255, 255, 255];
        let segmentation = segment(&image(4, 2, pixels), &VectorizeOptions::default());
        assert_eq!(segmentation.layer_count(), 1);
        assert_eq!(label_at(&segmentation, 4, 0, 0), 1);
        assert_eq!(label_at(&segmentation, 4, 3, 0), 0);
        assert_eq!(segmentation.paint(1), [255, 255, 255]);
    }

    #[test]
    fn opaque_image_separates_shapes_by_color() {
        let segmentation = segment(
            &opaque(
                5,
                2,
                &[
                    ([0, 0, 0], &[(0, 0), (1, 0)]),
                    ([200, 0, 0], &[(3, 0), (4, 0)]),
                ],
            ),
            &VectorizeOptions::default(),
        );
        assert_eq!(segmentation.layer_count(), 2);
        // A paleta é ordenada por luminância: o vermelho vem antes do preto.
        let first = segmentation.paint(1);
        let second = segmentation.paint(2);
        assert!(second[0] < 50);
        assert!(first[0] > 150);
    }

    #[test]
    fn invert_swaps_shape_and_background() {
        let image = image(
            4,
            1,
            vec![
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [255, 255, 255, 255],
                [255, 255, 255, 255],
            ],
        );
        let segmentation = segment(
            &image,
            &VectorizeOptions {
                invert: true,
                ..VectorizeOptions::default()
            },
        );
        assert_eq!(label_at(&segmentation, 4, 0, 0), 0);
        assert_eq!(label_at(&segmentation, 4, 3, 0), 1);
    }

    #[test]
    fn speckle_is_absorbed_by_neighbor_color() {
        // Fundo branco com bloco vermelho 2x2 e um pixel preto isolado
        // encostado nele.
        let image = opaque(
            5,
            3,
            &[
                ([200, 0, 0], &[(1, 1), (2, 1), (1, 2), (2, 2)]),
                ([0, 0, 0], &[(3, 1)]),
            ],
        );
        let segmentation = segment(&image, &VectorizeOptions::default());
        // O pixel preto é absorvido pelo vermelho: só sobra uma camada.
        assert_eq!(segmentation.layer_count(), 1);
        assert!(segmentation.paint(1)[0] > 150);
    }

    #[test]
    fn noise_is_kept_when_cleanup_is_disabled() {
        let image = opaque(
            5,
            3,
            &[
                ([200, 0, 0], &[(1, 1), (2, 1), (1, 2), (2, 2)]),
                ([0, 0, 0], &[(3, 1)]),
            ],
        );
        let segmentation = segment(
            &image,
            &VectorizeOptions {
                remove_noise: false,
                ..VectorizeOptions::default()
            },
        );
        assert_eq!(segmentation.layer_count(), 2);
    }

    #[test]
    fn colors_option_caps_the_palette() {
        let mut pixels = Vec::new();
        for y in 0..8u32 {
            for x in 0..8u32 {
                let value = ((x * 32) % 256) as u8;
                pixels.push([value, ((y * 31) % 256) as u8, 128, 255]);
            }
        }
        let segmentation = segment(
            &image(8, 8, pixels),
            &VectorizeOptions {
                colors: Some(3),
                ..VectorizeOptions::default()
            },
        );
        assert!(segmentation.layer_count() <= 3);
    }

    #[test]
    fn noisy_dark_border_is_detected_as_background() {
        // Fundo escuro com ruído tipo JPEG (±4 por canal) e um quadrado
        // claro. Comparar RGB exato não acharia o fundo e a imagem inteira
        // acabaria virando uma forma.
        let mut pixels = Vec::new();
        for y in 0..64u32 {
            for x in 0..64u32 {
                let noise = ((x * 7 + y * 13) % 5) as u8;
                let color = if (20..44).contains(&x) && (20..44).contains(&y) {
                    [250, 250, 250, 255]
                } else {
                    [18 + noise, 27 + noise, 44 + noise, 255]
                };
                pixels.push(color);
            }
        }
        let segmentation = segment(&image(64, 64, pixels), &VectorizeOptions::default());
        assert_eq!(segmentation.layer_count(), 1);
        let background = segmentation.background().expect("fundo dominante");
        assert!(background[2] > background[0], "fundo deve ser azulado");
        assert!(background[0] < 40, "fundo deve ser escuro");
    }

    #[test]
    fn dark_heterogeneous_border_uses_bright_ink() {
        // Borda em xadrez escuro (sem cor dominante) e um quadrado claro:
        // a polaridade deve escolher a tinta clara, não o fundo escuro.
        let mut pixels = Vec::new();
        for y in 0..64u32 {
            for x in 0..64u32 {
                let color = if (24..40).contains(&x) && (24..40).contains(&y) {
                    [240, 240, 240, 255]
                } else if (x + y) % 2 == 0 {
                    [10, 12, 16, 255]
                } else {
                    [20, 22, 26, 255]
                };
                pixels.push(color);
            }
        }
        let segmentation = segment(&image(64, 64, pixels), &VectorizeOptions::default());
        assert_eq!(segmentation.layer_count(), 1);
        assert_eq!(segmentation.paint(1), [240, 240, 240]);
    }

    #[test]
    fn anti_aliased_fringe_does_not_use_palette_colors() {
        // Quadrado azul sobre branco com uma franja de 2 px no tom médio
        // (anti-aliasing). A franja é visível, mas não representa uma cor da
        // imagem: se entrar na paleta, vira uma camada de contorno pontilhada.
        let mut pixels = Vec::new();
        for y in 0..64u32 {
            for x in 0..64u32 {
                let color = if (18..46).contains(&x) && (18..46).contains(&y) {
                    [56, 114, 165, 255]
                } else if (16..48).contains(&x) && (16..48).contains(&y) {
                    [150, 185, 210, 255]
                } else {
                    [255, 255, 255, 255]
                };
                pixels.push(color);
            }
        }
        let segmentation = segment(&image(64, 64, pixels), &VectorizeOptions::default());
        assert_eq!(segmentation.layer_count(), 1);
        assert_eq!(segmentation.paint(1), [56, 114, 165]);
        assert_eq!(segmentation.background(), Some([255, 255, 255]));
    }

    #[test]
    fn transparent_image_has_no_layers() {
        let segmentation = segment(
            &image(2, 2, vec![[0, 0, 0, 0]; 4]),
            &VectorizeOptions::default(),
        );
        assert_eq!(segmentation.layer_count(), 0);
    }
}
