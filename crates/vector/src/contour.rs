//! Extração de fronteiras (contornos) a partir de uma região da imagem.
//!
//! O algoritmo percorre as arestas da grade de cantos dos pixels (potrace
//! style): para cada pixel de forma, as arestas entre ele e o fundo recebem
//! orientação de modo que a forma fique sempre à direita do caminho. Andar
//! sempre preferindo virar à direita produz um laço fechado por componente:
//! contornos externos em um sentido, buracos no sentido oposto.
//!
//! O resultado é uma lista de polígonos em coordenadas de cantos
//! (`0..=width`, `0..=height`), pronta para simplificação e ajuste de
//! curva. O preenchimento final usa a regra `evenodd`, então buracos
//! funcionam independentemente do sentido.

use std::collections::HashMap;

use crate::curve::Point;

/// Um laço fechado de fronteira.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Contour {
    /// Vértices em ordem de caminhamento, sem repetir o primeiro no fim.
    pub points: Vec<Point>,
    /// Área orientada (shoelace). Positiva = contorno externo; negativa =
    /// buraco.
    pub area: f64,
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    from: (i64, i64),
    to: (i64, i64),
}

impl Edge {
    fn direction(&self) -> (i64, i64) {
        (self.to.0 - self.from.0, self.to.1 - self.from.1)
    }
}

/// Extrai todos os contornos de uma região.
///
/// `is_foreground(x, y)` define a região e deve retornar `false` fora da
/// imagem. `min_area` descarta laços cuja área absoluta seja menor que o
/// valor (equivalente ao `turdsize` do Potrace). Buracos órfãos — de um
/// contorno externo descartado — também são descartados, para não virar
/// mancha na regra `evenodd`.
pub(crate) fn extract(
    width: u32,
    height: u32,
    is_foreground: impl Fn(i64, i64) -> bool,
    min_area: f64,
) -> Vec<Contour> {
    let edges = boundary_edges(width, height, &is_foreground);
    let mut starts: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (index, edge) in edges.iter().enumerate() {
        starts.entry(edge.from).or_default().push(index);
    }

    let mut visited = vec![false; edges.len()];
    let mut contours: Vec<Contour> = Vec::new();

    for start in 0..edges.len() {
        if visited[start] {
            continue;
        }
        let start_vertex = edges[start].from;
        let mut points = vec![to_point(start_vertex)];
        let mut current = start;
        let mut guard = 0usize;

        loop {
            guard += 1;
            if guard > edges.len() + 1 {
                // Fronteira inconsistente: não deve acontecer com uma
                // máscara bem formada, mas evita laço infinito.
                break;
            }
            visited[current] = true;
            let edge = edges[current];
            if edge.to == start_vertex {
                break;
            }
            points.push(to_point(edge.to));

            let incoming = edge.direction();
            let Some(next) = next_edge(&edges, &starts, &visited, edge.to, incoming) else {
                break;
            };
            current = next;
        }

        if points.len() < 3 {
            continue;
        }
        let area = signed_area(&points);
        if area.abs() < min_area {
            continue;
        }
        contours.push(Contour { points, area });
    }

    drop_orphan_holes(contours)
}

fn to_point(vertex: (i64, i64)) -> Point {
    Point::new(vertex.0 as f64, vertex.1 as f64)
}

/// Constrói as arestas orientadas de fronteira (forma à direita).
fn boundary_edges(width: u32, height: u32, is_foreground: &impl Fn(i64, i64) -> bool) -> Vec<Edge> {
    let mut edges = Vec::new();
    for y in 0..height as i64 {
        for x in 0..width as i64 {
            if !is_foreground(x, y) {
                continue;
            }
            if !is_foreground(x, y - 1) {
                edges.push(Edge {
                    from: (x, y),
                    to: (x + 1, y),
                });
            }
            if !is_foreground(x + 1, y) {
                edges.push(Edge {
                    from: (x + 1, y),
                    to: (x + 1, y + 1),
                });
            }
            if !is_foreground(x, y + 1) {
                edges.push(Edge {
                    from: (x + 1, y + 1),
                    to: (x, y + 1),
                });
            }
            if !is_foreground(x - 1, y) {
                edges.push(Edge {
                    from: (x, y + 1),
                    to: (x, y),
                });
            }
        }
    }
    edges
}

/// Escolhe a próxima aresta no vértice, seguindo a regra da mão direita:
/// prefere virar à direita, depois seguir reto, depois à esquerda, e por
/// fim voltar.
fn next_edge(
    edges: &[Edge],
    starts: &HashMap<(i64, i64), Vec<usize>>,
    visited: &[bool],
    vertex: (i64, i64),
    incoming: (i64, i64),
) -> Option<usize> {
    let right = (-incoming.1, incoming.0);
    let left = (incoming.1, -incoming.0);
    let back = (-incoming.0, -incoming.1);
    let preferences = [right, incoming, left, back];

    let candidates = starts.get(&vertex)?;
    for direction in preferences {
        for &index in candidates {
            if !visited[index] && edges[index].direction() == direction {
                return Some(index);
            }
        }
    }
    None
}

/// Área orientada de um polígono (shoelace).
fn signed_area(points: &[Point]) -> f64 {
    let mut sum = 0.0;
    for i in 0..points.len() {
        let current = points[i];
        let next = points[(i + 1) % points.len()];
        sum += current.x * next.y - next.x * current.y;
    }
    sum / 2.0
}

/// Remove buracos cujo contorno externo foi descartado.
fn drop_orphan_holes(contours: Vec<Contour>) -> Vec<Contour> {
    let outers: Vec<Vec<Point>> = contours
        .iter()
        .filter(|contour| contour.area > 0.0)
        .map(|contour| contour.points.clone())
        .collect();
    let mut kept = Vec::with_capacity(contours.len());
    for contour in contours {
        if contour.area > 0.0 {
            kept.push(contour);
            continue;
        }
        let inside = outers
            .iter()
            .any(|outer| point_in_polygon(contour.points[0], outer));
        if inside {
            kept.push(contour);
        }
    }
    kept
}

/// Ponto dentro de polígono por ray casting.
fn point_in_polygon(point: Point, polygon: &[Point]) -> bool {
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let a = polygon[i];
        let b = polygon[j];
        let intersects = (a.y > point.y) != (b.y > point.y)
            && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x;
        if intersects {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Mask {
        width: u32,
        height: u32,
        foreground: Vec<bool>,
    }

    impl Mask {
        fn new(width: u32, height: u32, cells: &[(u32, u32)]) -> Self {
            let mut foreground = vec![false; (width * height) as usize];
            for &(x, y) in cells {
                foreground[y as usize * width as usize + x as usize] = true;
            }
            Self {
                width,
                height,
                foreground,
            }
        }

        fn extract(&self, min_area: f64) -> Vec<Contour> {
            extract(
                self.width,
                self.height,
                |x, y| {
                    x >= 0
                        && y >= 0
                        && x < i64::from(self.width)
                        && y < i64::from(self.height)
                        && self.foreground[y as usize * self.width as usize + x as usize]
                },
                min_area,
            )
        }
    }

    #[test]
    fn single_pixel_is_a_unit_square() {
        let contours = Mask::new(3, 3, &[(1, 1)]).extract(0.0);
        assert_eq!(contours.len(), 1);
        assert_eq!(contours[0].area, 1.0);
        assert_eq!(contours[0].points.len(), 4);
    }

    #[test]
    fn two_pixels_share_one_contour() {
        let contours = Mask::new(4, 2, &[(1, 0), (2, 0)]).extract(0.0);
        assert_eq!(contours.len(), 1);
        assert_eq!(contours[0].area, 2.0);
    }

    #[test]
    fn rectangle_area_matches_pixels() {
        let mut cells = Vec::new();
        for y in 1..4 {
            for x in 1..5 {
                cells.push((x, y));
            }
        }
        let contours = Mask::new(6, 6, &cells).extract(0.0);
        assert_eq!(contours.len(), 1);
        assert_eq!(contours[0].area, 12.0);
    }

    #[test]
    fn donut_keeps_hole_with_opposite_area() {
        let mut cells = Vec::new();
        for y in 1..6 {
            for x in 1..6 {
                let ring = x == 1 || x == 5 || y == 1 || y == 5;
                if ring {
                    cells.push((x, y));
                }
            }
        }
        let contours = Mask::new(7, 7, &cells).extract(0.0);
        assert_eq!(contours.len(), 2);
        let outer = contours.iter().find(|c| c.area > 0.0).unwrap();
        let hole = contours.iter().find(|c| c.area < 0.0).unwrap();
        assert_eq!(outer.area, 25.0);
        assert_eq!(hole.area, -9.0);
    }

    #[test]
    fn min_area_drops_speckle() {
        let mut cells = Vec::new();
        for y in 1..6 {
            for x in 1..6 {
                let ring = x == 1 || x == 5 || y == 1 || y == 5;
                if ring {
                    cells.push((x, y));
                }
            }
        }
        cells.push((10, 10));
        let contours = Mask::new(12, 12, &cells).extract(2.0);
        assert!(!contours.iter().any(|c| c.area == 1.0));
        assert!(contours.iter().any(|c| c.area == 25.0));
    }

    #[test]
    fn diagonal_pixels_are_separate_contours() {
        // Dois pixels que só se tocam na diagonal ficam em componentes
        // 4-conectados distintos.
        let contours = Mask::new(4, 4, &[(1, 1), (2, 2)]).extract(0.0);
        assert_eq!(contours.len(), 2);
    }
}
