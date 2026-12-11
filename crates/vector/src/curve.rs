//! Ajuste de curva: simplificação do polígono de fronteira e conversão em
//! segmentos de Bézier cúbicos.
//!
//! O contorno bruto da grade tem um vértice por canto de pixel. Dois passos
//! reduzem isso a um path legível:
//!
//! 1. **Douglas-Peucker** com `tolerance` px remove vértices que não
//!    carregam forma (trechos retos e degraus de escada).
//! 2. **Ajuste cúbico por mínimos quadrados** (algoritmo de Schneider): o
//!    polígono é dividido em trechos entre cantos e cada trecho recebe uma
//!    ou mais cúbicas. O ajuste *aproxima* os vértices em vez de interpolá-
//!    los, então a curva passa pelo meio dos degraus de 1 px da fronteira e
//!    o serrilhado desaparece. Cantos com ângulo fechado são preservados
//!    como âncoras exatas.
//!
//! `smoothing` (0.0–1.0) encurta as alças das cúbicas ajustadas; em 0.0 a
//! saída é o polígono simplificado puro.

/// Cosseno do ângulo a partir do qual um vértice é tratado como canto
/// (≈ 70°). Em um canto, as alças são zeradas para manter a quina.
const CORNER_COS: f64 = 0.342;

/// Fração da `tolerance` usada como erro máximo do ajuste de curva.
const ERROR_FACTOR: f64 = 1.0;

/// Ponto em coordenadas de pixels (origem no canto superior esquerdo).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub(crate) fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub(crate) fn add(self, other: Point) -> Point {
        Point::new(self.x + other.x, self.y + other.y)
    }

    pub(crate) fn sub(self, other: Point) -> Point {
        Point::new(self.x - other.x, self.y - other.y)
    }

    pub(crate) fn scale(self, factor: f64) -> Point {
        Point::new(self.x * factor, self.y * factor)
    }

    pub(crate) fn dot(self, other: Point) -> f64 {
        self.x * other.x + self.y * other.y
    }

    pub(crate) fn len(self) -> f64 {
        self.x.hypot(self.y)
    }

    pub(crate) fn normalized(self) -> Point {
        let len = self.len();
        if len <= f64::EPSILON {
            Point::new(0.0, 0.0)
        } else {
            self.scale(1.0 / len)
        }
    }

    fn distance(self, other: Point) -> f64 {
        self.sub(other).len()
    }
}

/// Segmento de um subpath fechado.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Segment {
    Line(Point),
    Cubic {
        c1: Point,
        c2: Point,
        to: Point,
    },
    Arc {
        r: f64,
        to: Point,
        large_arc: bool,
        sweep: bool,
    },
}

impl Segment {
    /// Ponto final do segmento.
    pub(crate) fn end(&self) -> Point {
        match self {
            Segment::Line(to) => *to,
            Segment::Cubic { to, .. } => *to,
            Segment::Arc { to, .. } => *to,
        }
    }
}

/// Um caminho fechado (`M ... Z`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SubPath {
    pub start: Point,
    pub segments: Vec<Segment>,
}

/// Simplifica um laço fechado com Douglas-Peucker.
///
/// O laço é cortado em dois no vértice mais distante do primeiro, cada
/// metade é simplificada como polilinha aberta e as duas são remontadas.
pub(crate) fn simplify_closed(ring: &[Point], tolerance: f64) -> Vec<Point> {
    let points = dedupe(ring);
    let n = points.len();
    if n <= 3 {
        return points;
    }

    let mut anchor = 0;
    let mut max_distance = -1.0;
    for (index, point) in points.iter().enumerate() {
        let distance = point.sub(points[0]).len();
        if distance > max_distance {
            max_distance = distance;
            anchor = index;
        }
    }
    if anchor == 0 {
        return points;
    }

    let first = douglas_peucker(&points[..=anchor], tolerance);
    let mut second_points = points[anchor..].to_vec();
    second_points.push(points[0]);
    let second = douglas_peucker(&second_points, tolerance);

    let mut out = Vec::with_capacity(first.len() + second.len());
    out.extend_from_slice(&first[..first.len() - 1]);
    out.extend_from_slice(&second[..second.len() - 1]);
    out
}

/// Converte o laço fechado em subpath cúbico por mínimos quadrados.
///
/// O polígono simplificado é dividido em trechos entre cantos e cada trecho
/// recebe uma ou mais cúbicas ajustadas (algoritmo de Schneider). Diferente
/// de interpolar os vértices, o ajuste aproxima a escada de pixels: a curva
/// passa pelo "meio" dos degraus, eliminando o serrilhado sem mover os
/// cantos.
pub(crate) fn fit_closed(ring: &[Point], tolerance: f64, smoothing: f32) -> SubPath {
    // Detalhe importante: o ajuste roda sobre o contorno **denso** (um ponto
    // por canto de pixel). Ajustar só os vértices esparsos do DP deixaria a
    // curva estourar entre eles; com os pontos densos o erro máximo medido
    // limita o desvio da curva à fronteira real.
    let dense = dedupe(ring);
    let points = simplify_closed(&dense, tolerance);
    let smoothing = f64::from(smoothing.clamp(0.0, 1.0));
    let n = points.len();

    if n == 0 {
        return SubPath {
            start: Point::new(0.0, 0.0),
            segments: Vec::new(),
        };
    }
    if n < 3 || smoothing <= f64::EPSILON {
        let mut segments = Vec::with_capacity(n);
        for point in points.iter().skip(1) {
            segments.push(Segment::Line(*point));
        }
        return SubPath {
            start: points[0],
            segments,
        };
    }

    // Um canto só é canto se os dois lados forem longos: os degraus de 1 px
    // da escada de pixels também têm 90°, mas lados curtos, e devem ser
    // suavizados como parte da curva.
    let min_edge = (tolerance * 2.0).max(2.0);
    let mut corner = vec![false; n];
    for index in 0..n {
        let previous = points[(index + n - 1) % n];
        let current = points[index];
        let next = points[(index + 1) % n];
        let incoming = current.sub(previous);
        let outgoing = next.sub(current);
        let incoming_len = incoming.len();
        let outgoing_len = outgoing.len();
        corner[index] = incoming_len >= min_edge
            && outgoing_len >= min_edge
            && incoming.dot(outgoing) / (incoming_len * outgoing_len) < CORNER_COS;
    }

    let mut anchors: Vec<usize> = (0..n).filter(|&index| corner[index]).collect();
    if anchors.is_empty() {
        // Sem cantos: divide o laço em dois trechos a partir do vértice mais
        // distante, para o ajuste ter começo e fim.
        let mut far = n / 2;
        let mut far_distance = -1.0;
        for index in 1..n {
            let distance = points[index].distance(points[0]);
            if distance > far_distance {
                far_distance = distance;
                far = index;
            }
        }
        anchors = vec![0, far];
    }

    // Converte os âncoras do polígono para índices no contorno denso.
    let anchor_indices: Vec<usize> = anchors
        .iter()
        .map(|&index| ring_index(&dense, points[index]))
        .collect();

    let mut segments = Vec::new();
    for (position, &start) in anchor_indices.iter().enumerate() {
        let next_position = (position + 1) % anchor_indices.len();
        let end = anchor_indices[next_position];
        let polygon_start = anchors[position];
        let polygon_end = anchors[next_position];
        let run = ring_run(&dense, start, end);
        if run.len() < 2 {
            continue;
        }
        if run.len() == 2 {
            segments.push(Segment::Line(run[1]));
            continue;
        }

        let start_tangent = if corner[polygon_start] {
            run[1].sub(run[0]).normalized()
        } else {
            let previous = points[(polygon_start + n - 1) % n];
            let next = points[(polygon_start + 1) % n];
            next.sub(previous).normalized()
        };
        let end_tangent = if corner[polygon_end] {
            run[run.len() - 2].sub(run[run.len() - 1]).normalized()
        } else {
            let previous = points[(polygon_end + n - 1) % n];
            let next = points[(polygon_end + 1) % n];
            previous.sub(next).normalized()
        };

        let circle = fit_circle(&run);
        let circular = circle
            .map(|(cx, cy, r)| circular_residual(&run, cx, cy, r) <= 1.5)
            .unwrap_or(false);

        let mut fitted = if circular {
            let (cx, cy, r) = circle.unwrap();
            let first = run[0];
            let last = run[run.len() - 1];
            let first_proj = project_to_circle(first, cx, cy, r);
            let last_proj = project_to_circle(last, cx, cy, r);
            let signed_span = signed_angular_span(&run, cx, cy);
            let large_arc = signed_span.abs() > std::f64::consts::PI;
            let sweep = signed_span >= 0.0;
            let mut out = Vec::new();
            if first_proj != first {
                out.push(Segment::Line(first_proj));
            }
            out.push(Segment::Arc {
                r,
                to: last_proj,
                large_arc,
                sweep,
            });
            if last_proj != last {
                out.push(Segment::Line(last));
            }
            out
        } else {
            fit_cubic(&run, start_tangent, end_tangent, tolerance * ERROR_FACTOR)
        };
        if smoothing < 1.0 {
            let mut cursor = run[0];
            for segment in &mut fitted {
                match segment {
                    Segment::Line(to) => cursor = *to,
                    Segment::Cubic { c1, c2, to } => {
                        *c1 = cursor.add(c1.sub(cursor).scale(smoothing));
                        *c2 = to.add(c2.sub(*to).scale(smoothing));
                        cursor = *to;
                    }
                    Segment::Arc { to, .. } => cursor = *to,
                }
            }
        }
        segments.append(&mut fitted);
    }

    SubPath {
        start: dense[anchor_indices[0]],
        segments,
    }
}

/// Índice do ponto no contorno denso (os vértices do polígono são cópias
/// exatas de pontos do contorno).
fn ring_index(ring: &[Point], point: Point) -> usize {
    ring.iter()
        .position(|&candidate| candidate == point)
        .unwrap_or(0)
}

/// Trecho do laço de `start` até `end` (inclusive), dando a volta se
/// necessário.
fn ring_run(points: &[Point], start: usize, end: usize) -> Vec<Point> {
    let n = points.len();
    let mut run = vec![points[start]];
    let mut index = start;
    loop {
        index = (index + 1) % n;
        run.push(points[index]);
        if index == end {
            break;
        }
    }
    run
}

/// Cúbica de Bézier com o ponto inicial explícito.
#[derive(Debug, Clone, Copy)]
struct Bezier {
    p0: Point,
    c1: Point,
    c2: Point,
    p3: Point,
}

impl Bezier {
    fn point(self, t: f64) -> Point {
        let (b0, b1, b2, b3) = bernstein(t);
        self.p0
            .scale(b0)
            .add(self.c1.scale(b1))
            .add(self.c2.scale(b2))
            .add(self.p3.scale(b3))
    }

    fn derivative(self, t: f64) -> Point {
        let v = 1.0 - t;
        let d0 = self.c1.sub(self.p0).scale(3.0 * v * v);
        let d1 = self.c2.sub(self.c1).scale(6.0 * v * t);
        let d2 = self.p3.sub(self.c2).scale(3.0 * t * t);
        d0.add(d1).add(d2)
    }

    fn second_derivative(self, t: f64) -> Point {
        let v = 1.0 - t;
        let a = self.p0.sub(self.c1.scale(2.0)).add(self.c2);
        let b = self.c1.sub(self.c2.scale(2.0)).add(self.p3);
        a.scale(6.0 * v).add(b.scale(6.0 * t))
    }

    fn to_segment(self) -> Segment {
        Segment::Cubic {
            c1: self.c1,
            c2: self.c2,
            to: self.p3,
        }
    }
}

fn bernstein(t: f64) -> (f64, f64, f64, f64) {
    let v = 1.0 - t;
    (v * v * v, 3.0 * t * v * v, 3.0 * t * t * v, t * t * t)
}

/// Ajusta um trecho aberto com cúbicas de Bézier, dividindo recursivamente
/// enquanto o erro máximo exceder `error` (algoritmo de Schneider).
fn fit_cubic(
    points: &[Point],
    start_tangent: Point,
    end_tangent: Point,
    error: f64,
) -> Vec<Segment> {
    let n = points.len();
    if n < 2 {
        return Vec::new();
    }
    let p0 = points[0];
    let p3 = points[n - 1];
    if n == 2 {
        let distance = p0.distance(p3) / 3.0;
        return vec![Segment::Cubic {
            c1: p0.add(start_tangent.scale(distance)),
            c2: p3.add(end_tangent.scale(distance)),
            to: p3,
        }];
    }

    let mut parameters = chord_length_parameterize(points);
    let mut bezier = generate_bezier(points, &parameters, start_tangent, end_tangent);
    let (mut max_error, mut split) = compute_max_error(points, &bezier, &parameters);

    if max_error < error {
        return vec![bezier.to_segment()];
    }

    // Reparametrização de Newton-Raphson: reduz o erro sem adicionar nós.
    for _ in 0..4 {
        parameters = reparameterize(points, &parameters, &bezier);
        bezier = generate_bezier(points, &parameters, start_tangent, end_tangent);
        let (reduced, reduced_split) = compute_max_error(points, &bezier, &parameters);
        max_error = reduced;
        split = reduced_split;
        if max_error < error {
            return vec![bezier.to_segment()];
        }
    }

    // Divide no ponto de maior erro.
    let split = split.clamp(1, n - 2);
    let center = points[split - 1].sub(points[split + 1]).normalized();
    let mut left = fit_cubic(&points[..=split], start_tangent, center, error);
    let right = fit_cubic(&points[split..], center.scale(-1.0), end_tangent, error);
    left.extend(right);
    left
}

/// Resolve os comprimentos das alças por mínimos quadrados, com as direções
/// das tangentes fixas nos extremos.
fn generate_bezier(
    points: &[Point],
    parameters: &[f64],
    start_tangent: Point,
    end_tangent: Point,
) -> Bezier {
    let p0 = points[0];
    let p3 = points[points.len() - 1];

    let mut c00 = 0.0;
    let mut c01 = 0.0;
    let mut c11 = 0.0;
    let mut x0 = 0.0;
    let mut x1 = 0.0;
    for (point, &t) in points.iter().zip(parameters) {
        let (b0, b1, b2, b3) = bernstein(t);
        let a = start_tangent.scale(b1);
        let b = end_tangent.scale(b2);
        c00 += a.dot(a);
        c01 += a.dot(b);
        c11 += b.dot(b);
        let rest = p0.scale(b0 + b1).add(p3.scale(b2 + b3));
        let difference = point.sub(rest);
        x0 += a.dot(difference);
        x1 += b.dot(difference);
    }

    let determinant = c00 * c11 - c01 * c01;
    let (mut alpha0, mut alpha1) = if determinant.abs() > 1e-12 {
        (
            (x0 * c11 - x1 * c01) / determinant,
            (c00 * x1 - c01 * x0) / determinant,
        )
    } else {
        (0.0, 0.0)
    };

    // Alças degeneradas (negativas ou nulas) voltam para o valor seguro de
    // um terço da corda.
    let chord = p0.distance(p3);
    let epsilon = 1e-6 * chord;
    if alpha0 < epsilon || alpha1 < epsilon {
        alpha0 = chord / 3.0;
        alpha1 = chord / 3.0;
    }

    Bezier {
        p0,
        c1: p0.add(start_tangent.scale(alpha0)),
        c2: p3.add(end_tangent.scale(alpha1)),
        p3,
    }
}

/// Parâmetros por comprimento de corda, normalizados em `0..=1`.
fn chord_length_parameterize(points: &[Point]) -> Vec<f64> {
    let mut parameters = vec![0.0; points.len()];
    for index in 1..points.len() {
        parameters[index] =
            parameters[index - 1] + points[index].distance(points[index - 1]).sqrt();
    }
    let total = *parameters.last().unwrap_or(&0.0);
    if total > f64::EPSILON {
        for parameter in &mut parameters {
            *parameter /= total;
        }
    }
    parameters
}

/// Ponto de maior desvio entre a cúbica e o trecho, e o índice para dividir.
fn compute_max_error(points: &[Point], bezier: &Bezier, parameters: &[f64]) -> (f64, usize) {
    let mut max_distance = 0.0;
    let mut split = points.len() / 2;
    for index in 1..points.len().saturating_sub(1) {
        let distance = bezier.point(parameters[index]).distance(points[index]);
        if distance >= max_distance {
            max_distance = distance;
            split = index;
        }
    }
    (max_distance, split)
}

/// Refina os parâmetros com uma iteração de Newton-Raphson por ponto.
fn reparameterize(points: &[Point], parameters: &[f64], bezier: &Bezier) -> Vec<f64> {
    points
        .iter()
        .zip(parameters)
        .map(|(point, &parameter)| {
            let mut t = parameter;
            for _ in 0..4 {
                let curve = bezier.point(t);
                let first = bezier.derivative(t);
                let second = bezier.second_derivative(t);
                let difference = curve.sub(*point);
                let denominator = first.dot(first) + difference.dot(second);
                if denominator.abs() < 1e-12 {
                    break;
                }
                t = (t - difference.dot(first) / denominator).clamp(0.0, 1.0);
            }
            t
        })
        .collect()
}

/// Ajuste de círculo por mínimos quadrados (Kåsa). Retorna (cx, cy, r).
#[allow(clippy::needless_range_loop)]
fn fit_circle(points: &[Point]) -> Option<(f64, f64, f64)> {
    if points.len() < 3 {
        return None;
    }
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    let mut syy = 0.0;
    let mut sx = 0.0;
    let mut sy = 0.0;
    let mut sxxx = 0.0;
    let mut sxxy = 0.0;
    let mut sxyy = 0.0;
    let mut syyy = 0.0;
    for p in points {
        let x = p.x;
        let y = p.y;
        let xx = x * x;
        let yy = y * y;
        sxx += xx;
        sxy += x * y;
        syy += yy;
        sx += x;
        sy += y;
        sxxx += xx * x;
        sxxy += xx * y;
        sxyy += x * yy;
        syyy += yy * y;
    }
    let n = points.len() as f64;
    let mut m = [[sxx, sxy, sx], [sxy, syy, sy], [sx, sy, n]];
    let mut rhs = [sxxx + sxyy, sxxy + syyy, sxx + syy];
    for col in 0..3 {
        let mut piv = col;
        let mut best = m[col][col].abs();
        for row in col + 1..3 {
            if m[row][col].abs() > best {
                best = m[row][col].abs();
                piv = row;
            }
        }
        if best < 1e-12 {
            return None;
        }
        if piv != col {
            m.swap(col, piv);
            rhs.swap(col, piv);
        }
        let pv = m[col][col];
        for row in col + 1..3 {
            let factor = m[row][col] / pv;
            for cidx in col..3 {
                m[row][cidx] -= factor * m[col][cidx];
            }
            rhs[row] -= factor * rhs[col];
        }
    }
    let mut sol = [0.0; 3];
    for i in (0..3).rev() {
        let mut s = rhs[i];
        for j in i + 1..3 {
            s -= m[i][j] * sol[j];
        }
        sol[i] = s / m[i][i];
    }
    let cx = sol[0] / 2.0;
    let cy = sol[1] / 2.0;
    let r2 = cx * cx + cy * cy + sol[2];
    if r2 <= 0.0 {
        return None;
    }
    Some((cx, cy, r2.sqrt()))
}

fn circular_residual(points: &[Point], cx: f64, cy: f64, r: f64) -> f64 {
    let mut max = 0.0;
    for p in points {
        let d = (p.x - cx).hypot(p.y - cy);
        let err = (d - r).abs();
        if err > max {
            max = err;
        }
    }
    max
}

fn signed_angular_span(points: &[Point], cx: f64, cy: f64) -> f64 {
    if points.len() < 2 {
        return 0.0;
    }
    let mut total = 0.0;
    for i in 0..points.len() - 1 {
        let a = points[i];
        let b = points[i + 1];
        let va = (a.x - cx, a.y - cy);
        let vb = (b.x - cx, b.y - cy);
        let cross = va.0 * vb.1 - va.1 * vb.0;
        let dot = va.0 * vb.0 + va.1 * vb.1;
        total += cross.atan2(dot);
    }
    total
}

fn project_to_circle(p: Point, cx: f64, cy: f64, r: f64) -> Point {
    let dx = p.x - cx;
    let dy = p.y - cy;
    let len = (dx * dx + dy * dy).sqrt();
    if len <= f64::EPSILON {
        return p;
    }
    Point::new(cx + dx / len * r, cy + dy / len * r)
}

fn dedupe(ring: &[Point]) -> Vec<Point> {
    let mut points: Vec<Point> = Vec::with_capacity(ring.len());
    for &point in ring {
        if points.last() != Some(&point) {
            points.push(point);
        }
    }
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    points
}

fn douglas_peucker(points: &[Point], tolerance: f64) -> Vec<Point> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;

    let mut stack = vec![(0usize, points.len() - 1)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let mut farthest = start;
        let mut farthest_distance = -1.0;
        for index in start + 1..end {
            let distance = distance_to_segment(points[index], points[start], points[end]);
            if distance > farthest_distance {
                farthest_distance = distance;
                farthest = index;
            }
        }
        if farthest_distance > tolerance {
            keep[farthest] = true;
            stack.push((start, farthest));
            stack.push((farthest, end));
        }
    }

    points
        .iter()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(*point))
        .collect()
}

/// Distância de um ponto ao segmento `a`–`b`.
pub(crate) fn distance_to_segment(point: Point, a: Point, b: Point) -> f64 {
    let ab = b.sub(a);
    let len_squared = ab.dot(ab);
    if len_squared <= f64::EPSILON {
        return point.distance(a);
    }
    let t = (point.sub(a).dot(ab) / len_squared).clamp(0.0, 1.0);
    point.distance(a.add(ab.scale(t)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(size: f64) -> Vec<Point> {
        vec![
            Point::new(0.0, 0.0),
            Point::new(size, 0.0),
            Point::new(size, size),
            Point::new(0.0, size),
        ]
    }

    #[test]
    fn square_survives_simplification_with_four_corners() {
        let simplified = simplify_closed(&square(10.0), 1.0);
        assert_eq!(simplified.len(), 4);
    }

    #[test]
    fn collinear_step_points_are_removed() {
        let mut ring = Vec::new();
        for x in 0..=10 {
            ring.push(Point::new(x as f64, 0.0));
        }
        for y in 1..=10 {
            ring.push(Point::new(10.0, y as f64));
        }
        for x in (0..10).rev() {
            ring.push(Point::new(x as f64, 10.0));
        }
        for y in (1..10).rev() {
            ring.push(Point::new(0.0, y as f64));
        }
        let simplified = simplify_closed(&ring, 1.0);
        assert_eq!(simplified.len(), 4);
    }

    #[test]
    fn smoothing_zero_emits_lines() {
        let path = fit_closed(&square(10.0), 1.0, 0.0);
        assert!(path.segments.iter().all(|s| matches!(s, Segment::Line(_))));
    }

    #[test]
    fn sharp_corners_stay_sharp() {
        let path = fit_closed(&square(10.0), 1.0, 1.0);
        assert_eq!(path.segments.len(), 4);
        assert!(path.segments.iter().all(|s| matches!(s, Segment::Line(_))));
    }

    #[test]
    fn smooth_polygon_becomes_cubics() {
        let count = 64;
        let ring: Vec<Point> = (0..count)
            .map(|index| {
                let angle = index as f64 / count as f64 * std::f64::consts::TAU;
                Point::new(50.0 + 40.0 * angle.cos(), 50.0 + 40.0 * angle.sin())
            })
            .collect();
        let path = fit_closed(&ring, 0.5, 1.0);
        assert!(path
            .segments
            .iter()
            .any(|segment| matches!(segment, Segment::Cubic { .. } | Segment::Arc { .. })));
    }

    #[test]
    fn staircase_is_approximated_not_interpolated() {
        // Degraus de 1 px ao longo de uma diagonal: o ajuste deve seguir a
        // reta média, e não cada quina da escada.
        let mut ring = Vec::new();
        for step in 0..10 {
            let base = step as f64;
            ring.push(Point::new(base, base));
            ring.push(Point::new(base + 1.0, base));
            ring.push(Point::new(base + 1.0, base + 1.0));
        }
        for step in (0..10).rev() {
            let base = step as f64;
            ring.push(Point::new(base + 1.0, base + 10.0));
            ring.push(Point::new(base, base + 10.0));
        }
        let path = fit_closed(&ring, 1.0, 1.0);
        assert!(path.segments.len() < ring.len() / 2);
    }
}
