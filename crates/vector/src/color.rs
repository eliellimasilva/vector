//! Conversão de cor e quantização de paleta em OKLab.
//!
//! OKLab é o espaço usado para decidir "quão diferentes" duas cores são. Ele
//! é perceptual: distâncias pequenas correspondem a diferenças que o olho vê
//! como pequenas, o que é exatamente o que queremos ao reduzir uma foto ou
//! ilustração a uma paleta.
//!
//! A quantização é determinística: os bins do histograma são percorridos em
//! ordem e a inicialização do k-means usa um gerador com semente fixa. A
//! mesma imagem gera sempre a mesma paleta.

/// Um gerador pseudoaleatório mínimo e determinístico (xorshift64*).
struct Rng(u64);

impl Rng {
    fn new() -> Self {
        Rng(0x9e37_79b9_7f4a_7c15)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// Número em `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Converte sRGB (0–255) para OKLab.
pub(crate) fn srgb_to_oklab(rgb: [u8; 3]) -> [f32; 3] {
    let linear = |channel: u8| {
        let c = f64::from(channel) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let r = linear(rgb[0]);
    let g = linear(rgb[1]);
    let b = linear(rgb[2]);

    let l = 0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b;
    let m = 0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b;
    let s = 0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b;

    let l = l.cbrt();
    let m = m.cbrt();
    let s = s.cbrt();

    [
        (0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s) as f32,
        (1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s) as f32,
        (0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s) as f32,
    ]
}

/// Converte OKLab de volta para sRGB (0–255), com *clamp* nos canais.
pub(crate) fn oklab_to_srgb(lab: [f32; 3]) -> [u8; 3] {
    let l = f64::from(lab[0]);
    let a = f64::from(lab[1]);
    let b = f64::from(lab[2]);

    let l_ = l + 0.396_337_777_4 * a + 0.215_803_757_3 * b;
    let m_ = l - 0.105_561_345_8 * a - 0.063_854_172_8 * b;
    let s_ = l - 0.089_484_177_5 * a - 1.291_485_548_0 * b;

    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    let r = 4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s;
    let g = -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s;
    let b = -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s;

    let encode = |c: f64| {
        let c = c.clamp(0.0, 1.0);
        let srgb = if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        };
        (srgb * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [encode(r), encode(g), encode(b)]
}

/// Distância euclidiana ao quadrado em OKLab.
pub(crate) fn distance_squared(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    dl * dl + da * da + db * db
}

/// Índice do centro de paleta mais próximo (empate: menor índice).
pub(crate) fn nearest(lab: [f32; 3], palette: &[[f32; 3]]) -> usize {
    let mut best = 0;
    let mut best_distance = f32::INFINITY;
    for (index, entry) in palette.iter().enumerate() {
        let distance = distance_squared(lab, *entry);
        if distance < best_distance {
            best_distance = distance;
            best = index;
        }
    }
    best
}

/// Ordena a paleta por luminância decrescente e, no empate, por RGB.
///
/// Colocar os tons claros primeiro estabiliza a ordem das camadas (o fundo
/// claro tende a ser desenhado antes) e torna a saída previsível.
pub(crate) fn sort_palette(palette: &mut [[u8; 3]]) {
    palette.sort_by(|a, b| {
        let la = srgb_to_oklab(*a)[0];
        let lb = srgb_to_oklab(*b)[0];
        lb.total_cmp(&la).then_with(|| a.cmp(b))
    });
}

/// Distância mínima (OKLab) entre dois centros para que representem cores
/// diferentes. Centros mais próximos que isso vêm de ruído de compressão ou
/// de variações imperceptíveis de uma mesma cor sólida: mantê-los separados
/// só fragmenta a máscara em milhares de manchas.
const MIN_CENTER_DISTANCE: f32 = 0.04;

/// Quantiza um histograma de cores em no máximo `max_colors` entradas.
///
/// `histogram` é uma lista de `(cor, peso)` com cores distintas, em ordem
/// determinística. Se já couber em `max_colors`, as cores são devolvidas
/// como estão (sem misturar). Caso contrário, roda k-means ponderado em
/// OKLab com inicialização k-means++ determinística e depois funde centros
/// que representam a mesma cor.
pub(crate) fn quantize(histogram: &[([u8; 3], u64)], max_colors: usize) -> Vec<[u8; 3]> {
    if histogram.is_empty() {
        return Vec::new();
    }
    let max_colors = max_colors.max(1);
    if histogram.len() <= max_colors {
        return histogram.iter().map(|(color, _)| *color).collect();
    }

    let samples: Vec<([f32; 3], f64)> = histogram
        .iter()
        .map(|(color, weight)| (srgb_to_oklab(*color), *weight as f64))
        .collect();

    let mut centers = kmeans_plus_plus(&samples, max_colors);
    let mut assignments = vec![usize::MAX; samples.len()];

    for _ in 0..24 {
        let mut changed = false;
        for (index, (lab, _)) in samples.iter().enumerate() {
            let mut best = 0;
            let mut best_distance = f64::INFINITY;
            for (center_index, center) in centers.iter().enumerate() {
                let dl = f64::from(lab[0] - center[0]);
                let da = f64::from(lab[1] - center[1]);
                let db = f64::from(lab[2] - center[2]);
                let distance = dl * dl + da * da + db * db;
                if distance < best_distance {
                    best_distance = distance;
                    best = center_index;
                }
            }
            if assignments[index] != best {
                assignments[index] = best;
                changed = true;
            }
        }

        let mut sums = vec![[0.0f64; 3]; centers.len()];
        let mut weights = vec![0.0f64; centers.len()];
        for (index, (lab, weight)) in samples.iter().enumerate() {
            let cluster = assignments[index];
            sums[cluster][0] += f64::from(lab[0]) * weight;
            sums[cluster][1] += f64::from(lab[1]) * weight;
            sums[cluster][2] += f64::from(lab[2]) * weight;
            weights[cluster] += weight;
        }
        for (cluster, center) in centers.iter_mut().enumerate() {
            if weights[cluster] > 0.0 {
                *center = [
                    (sums[cluster][0] / weights[cluster]) as f32,
                    (sums[cluster][1] / weights[cluster]) as f32,
                    (sums[cluster][2] / weights[cluster]) as f32,
                ];
            }
        }
        if !changed {
            break;
        }
    }

    let mut center_weights = vec![0.0f64; centers.len()];
    for (index, (_, weight)) in samples.iter().enumerate() {
        center_weights[assignments[index]] += weight;
    }
    let mut merged: Vec<([f32; 3], f64)> = centers
        .iter()
        .zip(&center_weights)
        .filter(|(_, weight)| **weight > 0.0)
        .map(|(center, weight)| (*center, *weight))
        .collect();
    merge_close_centers(&mut merged);

    let mut palette: Vec<[u8; 3]> = merged.iter().map(|(lab, _)| oklab_to_srgb(*lab)).collect();
    // Dois centros podem arredondar para a mesma cor; deduplica.
    palette.sort();
    palette.dedup();
    sort_palette(&mut palette);
    palette
}

/// Funde centros de paleta mais próximos que [`MIN_CENTER_DISTANCE`].
///
/// O k-means dividido em `k` centros sempre aloca cores para todo o espaço,
/// mesmo quando a imagem tem só duas cores sólidas com ruído: os centros
/// extras acabam nos tons imperceptivelmente diferentes do mesmo preenchimento
/// e cada um vira uma camada (`<path>`) própria. Fundir os centros parecidos
/// mantém a geometria — os pixels afetados são reatribuídos à cor vizinha
/// mais próxima — e reduz drasticamente o número de formas.
fn merge_close_centers(centers: &mut Vec<([f32; 3], f64)>) {
    let limit = MIN_CENTER_DISTANCE * MIN_CENTER_DISTANCE;
    loop {
        let mut best: Option<(usize, usize, f32)> = None;
        for i in 0..centers.len() {
            for j in (i + 1)..centers.len() {
                let distance = distance_squared(centers[i].0, centers[j].0);
                if distance <= limit && best.is_none_or(|(_, _, current)| distance < current) {
                    best = Some((i, j, distance));
                }
            }
        }
        let Some((i, j, _)) = best else { break };
        let (center_i, weight_i) = centers[i];
        let (center_j, weight_j) = centers[j];
        let weight = weight_i + weight_j;
        centers[i] = (
            [
                ((center_i[0] as f64 * weight_i + center_j[0] as f64 * weight_j) / weight) as f32,
                ((center_i[1] as f64 * weight_i + center_j[1] as f64 * weight_j) / weight) as f32,
                ((center_i[2] as f64 * weight_i + center_j[2] as f64 * weight_j) / weight) as f32,
            ],
            weight,
        );
        centers.remove(j);
    }
}

/// Inicialização k-means++ determinística e ponderada.
fn kmeans_plus_plus(samples: &[([f32; 3], f64)], k: usize) -> Vec<[f32; 3]> {
    let mut centers = Vec::with_capacity(k);
    // Primeiro centro: o bin de maior peso (determinístico, sem sorteio).
    let mut first = 0;
    for (index, (_, weight)) in samples.iter().enumerate() {
        if *weight > samples[first].1 {
            first = index;
        }
    }
    centers.push(samples[first].0);

    let mut rng = Rng::new();
    let mut distances = vec![f64::INFINITY; samples.len()];
    while centers.len() < k {
        let last = *centers.last().expect("pelo menos um centro");
        let mut total = 0.0;
        for (index, (lab, weight)) in samples.iter().enumerate() {
            let dl = f64::from(lab[0] - last[0]);
            let da = f64::from(lab[1] - last[1]);
            let db = f64::from(lab[2] - last[2]);
            let distance = dl * dl + da * da + db * db;
            if distance < distances[index] {
                distances[index] = distance;
            }
            if distances[index].is_finite() {
                total += distances[index] * weight;
            }
        }
        if total <= 0.0 {
            // Todas as cores já coincidem com um centro.
            break;
        }
        let mut target = rng.unit() * total;
        let mut chosen = samples.len() - 1;
        for (index, (_, weight)) in samples.iter().enumerate() {
            if !distances[index].is_finite() {
                continue;
            }
            target -= distances[index] * weight;
            if target <= 0.0 {
                chosen = index;
                break;
            }
        }
        centers.push(samples[chosen].0);
    }
    centers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_roundtrip_is_stable() {
        for color in [
            [0, 0, 0],
            [255, 255, 255],
            [200, 30, 30],
            [30, 60, 220],
            [10, 120, 200],
            [128, 128, 128],
        ] {
            let roundtrip = oklab_to_srgb(srgb_to_oklab(color));
            assert_eq!(roundtrip, color, "cor {color:?} mudou no roundtrip");
        }
    }

    #[test]
    fn quantization_respects_max_colors_and_is_deterministic() {
        let mut histogram = Vec::new();
        for i in 0..64u8 {
            histogram.push(([i * 4, 255 - i * 3, i * 2], 100 + u64::from(i)));
        }
        let first = quantize(&histogram, 8);
        let second = quantize(&histogram, 8);
        assert_eq!(first, second);
        assert!(first.len() <= 8);
        assert!(!first.is_empty());
    }

    #[test]
    fn small_histogram_is_returned_unchanged() {
        let histogram = vec![([1, 2, 3], 5), ([9, 8, 7], 2)];
        let palette = quantize(&histogram, 16);
        assert!(palette.contains(&[1, 2, 3]));
        assert!(palette.contains(&[9, 8, 7]));
    }

    #[test]
    fn near_duplicate_centers_are_merged() {
        // Três variações imperceptíveis do mesmo azul (ruído de compressão)
        // e um amarelo distinto: os azuis devem virar um centro só.
        let mut centers = vec![
            (srgb_to_oklab([56, 114, 165]), 1000.0),
            (srgb_to_oklab([57, 118, 169]), 900.0),
            (srgb_to_oklab([55, 110, 161]), 800.0),
            (srgb_to_oklab([255, 220, 80]), 700.0),
        ];
        merge_close_centers(&mut centers);
        assert_eq!(centers.len(), 2);
        assert!(centers.iter().any(|(_, weight)| *weight == 2700.0));
    }

    #[test]
    fn palette_is_sorted_by_lightness() {
        let mut palette = [[0, 0, 0], [255, 255, 255], [128, 128, 128]];
        sort_palette(&mut palette);
        assert_eq!(palette[0], [255, 255, 255]);
        assert_eq!(palette[2], [0, 0, 0]);
    }
}
