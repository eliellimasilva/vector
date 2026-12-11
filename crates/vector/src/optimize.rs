//! Passe de otimização sobre os subpaths já ajustados.
//!
//! Roda **depois** do ajuste de curva e **antes** do writer. Ele nunca
//! reajusta geometria de forma perceptível: apenas remove o que não
//! acrescenta nada ao desenho.
//!
//! - quantiza coordenadas para 2 casas decimais (mesma precisão do SVG);
//! - remove segmentos de comprimento zero;
//! - converte cúbicas que são praticamente retas em linhas;
//! - funde linhas consecutivas colineares;
//! - remove a linha final que volta ao início (o `Z` já fecha o path).

use crate::curve::{distance_to_segment, Point, Segment, SubPath};

/// Coordenadas são quantizadas para múltiplos deste valor.
pub(crate) const COORDINATE_PRECISION: f64 = 0.01;

/// Desvio máximo (px) para considerar uma cúbica como reta.
const LINE_FLATNESS: f64 = 0.05;

/// Limpa um subpath fechado.
pub(crate) fn cleanup(subpath: &mut SubPath) {
    let start = quantize_point(subpath.start);
    let mut cursor = start;
    let mut last_start = start;
    let mut result: Vec<Segment> = Vec::with_capacity(subpath.segments.len());

    for segment in &subpath.segments {
        let segment = simplify(segment, cursor);
        let Some(segment) = segment else {
            continue;
        };

        let segment_start = cursor;
        cursor = segment.end();

        if let Some(Segment::Line(previous_to)) = result.last() {
            if let Segment::Line(to) = &segment {
                let a = previous_to.sub(last_start);
                let b = to.sub(*previous_to);
                let cross = a.x * b.y - a.y * b.x;
                if cross.abs() <= 1e-9 && a.dot(b) > 0.0 {
                    if let Some(Segment::Line(previous_to)) = result.last_mut() {
                        *previous_to = *to;
                    }
                    continue;
                }
            }
        }

        last_start = segment_start;
        result.push(segment);
    }

    // O `Z` do SVGs fecha o path; a linha de volta ao início é redundante.
    if let Some(Segment::Line(to)) = result.last() {
        if same(*to, start) {
            result.pop();
        }
    }

    subpath.start = start;
    subpath.segments = result;
}

fn simplify(segment: &Segment, from: Point) -> Option<Segment> {
    match segment {
        Segment::Line(to) => {
            let to = quantize_point(*to);
            if same(to, from) {
                None
            } else {
                Some(Segment::Line(to))
            }
        }
        Segment::Cubic { c1, c2, to } => {
            let c1 = quantize_point(*c1);
            let c2 = quantize_point(*c2);
            let to = quantize_point(*to);
            if same(to, from) && same(c1, from) && same(c2, from) {
                return None;
            }
            let flat = distance_to_segment(c1, from, to) <= LINE_FLATNESS
                && distance_to_segment(c2, from, to) <= LINE_FLATNESS;
            if flat {
                if same(to, from) {
                    None
                } else {
                    Some(Segment::Line(to))
                }
            } else {
                Some(Segment::Cubic { c1, c2, to })
            }
        }
        Segment::Arc {
            r,
            to,
            large_arc,
            sweep,
        } => {
            let to = quantize_point(*to);
            let r = quantize(*r);
            if same(to, from) || r <= 0.0 {
                None
            } else {
                Some(Segment::Arc {
                    r,
                    to,
                    large_arc: *large_arc,
                    sweep: *sweep,
                })
            }
        }
    }
}

fn quantize(value: f64) -> f64 {
    (value / COORDINATE_PRECISION).round() * COORDINATE_PRECISION
}

fn quantize_point(point: Point) -> Point {
    Point::new(quantize(point.x), quantize(point.y))
}

fn same(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subpath(start: Point, segments: Vec<Segment>) -> SubPath {
        SubPath { start, segments }
    }

    #[test]
    fn quantizes_coordinates_to_two_decimals() {
        let mut path = subpath(
            Point::new(0.004, 0.0),
            vec![Segment::Line(Point::new(10.006, 0.0))],
        );
        cleanup(&mut path);
        assert_eq!(path.start, Point::new(0.0, 0.0));
        assert_eq!(path.segments, vec![Segment::Line(Point::new(10.01, 0.0))]);
    }

    #[test]
    fn removes_zero_length_and_closing_lines() {
        let mut path = subpath(
            Point::new(0.0, 0.0),
            vec![
                Segment::Line(Point::new(0.0, 0.0)),
                Segment::Line(Point::new(5.0, 0.0)),
                Segment::Line(Point::new(5.0, 5.0)),
                Segment::Line(Point::new(0.0, 5.0)),
                Segment::Line(Point::new(0.0, 0.0)),
            ],
        );
        cleanup(&mut path);
        assert_eq!(
            path.segments,
            vec![
                Segment::Line(Point::new(5.0, 0.0)),
                Segment::Line(Point::new(5.0, 5.0)),
                Segment::Line(Point::new(0.0, 5.0)),
            ]
        );
    }

    #[test]
    fn merges_collinear_lines() {
        let mut path = subpath(
            Point::new(0.0, 0.0),
            vec![
                Segment::Line(Point::new(5.0, 0.0)),
                Segment::Line(Point::new(9.0, 0.0)),
                Segment::Line(Point::new(9.0, 4.0)),
                Segment::Line(Point::new(0.0, 0.0)),
            ],
        );
        cleanup(&mut path);
        assert_eq!(
            path.segments,
            vec![
                Segment::Line(Point::new(9.0, 0.0)),
                Segment::Line(Point::new(9.0, 4.0)),
            ]
        );
    }

    #[test]
    fn flat_cubic_becomes_line() {
        let mut path = subpath(
            Point::new(0.0, 0.0),
            vec![
                Segment::Cubic {
                    c1: Point::new(3.0, 0.0),
                    c2: Point::new(6.0, 0.0),
                    to: Point::new(9.0, 0.0),
                },
                Segment::Line(Point::new(9.0, 9.0)),
                Segment::Line(Point::new(0.0, 9.0)),
            ],
        );
        cleanup(&mut path);
        assert_eq!(path.segments[0], Segment::Line(Point::new(9.0, 0.0)));
    }

    #[test]
    fn curved_cubic_is_kept() {
        let mut path = subpath(
            Point::new(0.0, 0.0),
            vec![
                Segment::Cubic {
                    c1: Point::new(0.0, 5.0),
                    c2: Point::new(5.0, 5.0),
                    to: Point::new(5.0, 0.0),
                },
                Segment::Line(Point::new(0.0, 0.0)),
            ],
        );
        cleanup(&mut path);
        assert!(matches!(path.segments[0], Segment::Cubic { .. }));
    }
}
