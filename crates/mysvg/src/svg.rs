//! Escrita do documento SVG a partir da representação de formas.
//!
//! O writer é determinístico por construção: percorre as formas na ordem
//! recebida, sem mapas iterados, e formata números com no máximo duas casas
//! decimais (zeros à direita removidos).
//!
//! Formas da mesma cor são agrupadas em um único `<g fill="...">` com
//! `fill-rule="evenodd"`, e o path usa os comandos compactos `H`/`V` para
//! trechos alinhados aos eixos. Isso reduz bastante o tamanho de saída em
//! imagens com poucas cores (logos, ícones, diagramas).

use crate::curve::{Point, Segment, SubPath};
use crate::SvgDocument;

/// Uma forma preenchida com uma cor (vira um `<path>` no SVG).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    pub fill: [u8; 3],
    pub subpaths: Vec<SubPath>,
}

/// Monta o documento SVG completo, agrupando paths pela cor de preenchimento.
///
/// Quando a entrada é opaca e tem uma cor de fundo dominante, o fundo é
/// pintado como um `<rect>` de página inteira. Sem ele o SVG ficaria
/// transparente e um fundo escuro com texto claro (por exemplo) perderia o
/// contraste original.
pub(crate) fn write_svg(
    width: u32,
    height: u32,
    background: Option<[u8; 3]>,
    shapes: &[Shape],
) -> SvgDocument {
    let mut svg = String::new();
    svg.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\n"
    ));
    if let Some(background) = background {
        svg.push_str(&format!(
            "  <rect width=\"{width}\" height=\"{height}\" fill=\"{}\"/>\n",
            hex(background)
        ));
    }

    for (fill, subpaths) in group_by_fill(shapes) {
        if subpaths.is_empty() {
            continue;
        }
        // Todos os subpaths da mesma cor vão no mesmo `<path>`: a regra
        // `evenodd` só anula buracos entre subpaths do mesmo elemento.
        let mut data = String::new();
        for subpath in subpaths {
            data.push_str(&path_data(subpath));
        }
        svg.push_str(&format!(
            "  <g fill=\"{}\" fill-rule=\"evenodd\">\n",
            hex(fill)
        ));
        svg.push_str(&format!("    <path d=\"{data}\"/>\n"));
        svg.push_str("  </g>\n");
    }

    svg.push_str("</svg>\n");
    SvgDocument::new(svg)
}

fn group_by_fill(shapes: &[Shape]) -> Vec<([u8; 3], Vec<&SubPath>)> {
    let mut groups: Vec<([u8; 3], Vec<&SubPath>)> = Vec::new();
    for shape in shapes {
        if shape.subpaths.is_empty() {
            continue;
        }
        match groups.iter_mut().find(|(fill, _)| *fill == shape.fill) {
            Some((_, subpaths)) => subpaths.extend(shape.subpaths.iter()),
            None => groups.push((shape.fill, shape.subpaths.iter().collect())),
        }
    }
    groups
}

/// Monta o `d` de um subpath fechado.
///
/// Formato compacto: sem espaço depois dos comandos, `H`/`V` para trechos
/// retos alinhados aos eixos e `Z` no fim.
fn path_data(subpath: &SubPath) -> String {
    let mut data = PathData::new(subpath.start);
    for segment in &subpath.segments {
        match segment {
            Segment::Line(to) => data.line_to(*to),
            Segment::Cubic { c1, c2, to } => data.cubic_to(*c1, *c2, *to),
            Segment::Arc {
                r,
                to,
                large_arc,
                sweep,
            } => data.arc_to(*r, *to, *large_arc, *sweep),
        }
    }
    data.finish()
}

struct PathData {
    buffer: String,
    x: f64,
    y: f64,
}

impl PathData {
    fn new(start: Point) -> Self {
        let mut this = Self {
            buffer: String::new(),
            x: start.x,
            y: start.y,
        };
        this.buffer.push('M');
        this.number(start.x);
        this.number(start.y);
        this
    }

    fn line_to(&mut self, to: Point) {
        if approximately(to.y, self.y) {
            self.buffer.push('H');
            self.number(to.x);
        } else if approximately(to.x, self.x) {
            self.buffer.push('V');
            self.number(to.y);
        } else {
            self.buffer.push('L');
            self.number(to.x);
            self.number(to.y);
        }
        self.x = to.x;
        self.y = to.y;
    }

    fn cubic_to(&mut self, c1: Point, c2: Point, to: Point) {
        self.buffer.push('C');
        self.number(c1.x);
        self.number(c1.y);
        self.number(c2.x);
        self.number(c2.y);
        self.number(to.x);
        self.number(to.y);
        self.x = to.x;
        self.y = to.y;
    }

    fn arc_to(&mut self, r: f64, to: Point, large_arc: bool, sweep: bool) {
        self.buffer.push('A');
        self.number(r);
        self.number(r);
        self.number(0.0);
        if !self.buffer.ends_with(' ') {
            self.buffer.push(' ');
        }
        self.buffer.push(if large_arc { '1' } else { '0' });
        self.buffer.push(' ');
        self.buffer.push(if sweep { '1' } else { '0' });
        self.number(to.x);
        self.number(to.y);
        self.x = to.x;
        self.y = to.y;
    }

    fn finish(mut self) -> String {
        self.buffer.push('Z');
        self.buffer
    }

    /// Escreve um número, separando do anterior só quando necessário.
    fn number(&mut self, value: f64) {
        let text = format_number(value);
        let previous = self.buffer.chars().last().unwrap_or(' ');
        if previous.is_ascii_digit() || previous == '.' {
            self.buffer.push(' ');
        }
        self.buffer.push_str(&text);
    }
}

fn approximately(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// Formata um número com até 2 casas, sem zeros à direita e sem `-0`.
fn format_number(value: f64) -> String {
    let mut text = format!("{value:.2}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        text.clear();
        text.push('0');
    }
    text
}

fn hex(color: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(size: f64) -> SubPath {
        SubPath {
            start: Point::new(0.0, 0.0),
            segments: vec![
                Segment::Line(Point::new(size, 0.0)),
                Segment::Line(Point::new(size, size)),
                Segment::Line(Point::new(0.0, size)),
            ],
        }
    }

    #[test]
    fn numbers_are_compact() {
        assert_eq!(format_number(1.0), "1");
        assert_eq!(format_number(1.5), "1.5");
        assert_eq!(format_number(1.234), "1.23");
        assert_eq!(format_number(-0.001), "0");
        assert_eq!(format_number(0.004), "0");
    }

    #[test]
    fn path_uses_axis_shorthands() {
        assert_eq!(path_data(&square(4.0)), "M0 0H4V4H0Z");
    }

    #[test]
    fn writes_document_with_viewbox_and_group() {
        let shape = Shape {
            fill: [255, 0, 16],
            subpaths: vec![square(4.0)],
        };
        let svg = write_svg(4, 4, None, &[shape]);
        let text = svg.as_str();
        assert!(text.starts_with("<?xml"));
        assert!(text.contains("viewBox=\"0 0 4 4\""));
        assert!(text.contains("<g fill=\"#ff0010\" fill-rule=\"evenodd\">"));
        assert!(text.contains("<path d=\"M0 0H4V4H0Z\"/>"));
        assert!(text.trim_end().ends_with("</svg>"));
    }

    #[test]
    fn groups_shapes_of_the_same_color() {
        let red = Shape {
            fill: [255, 0, 0],
            subpaths: vec![square(4.0)],
        };
        let blue = Shape {
            fill: [0, 0, 255],
            subpaths: vec![square(2.0)],
        };
        let red_again = Shape {
            fill: [255, 0, 0],
            subpaths: vec![square(1.0)],
        };
        let svg = write_svg(4, 4, None, &[red, blue, red_again]);
        let text = svg.as_str();
        assert_eq!(text.matches("<g ").count(), 2);
        assert_eq!(text.matches("fill=\"#ff0000\"").count(), 1);
        // Um path por grupo, com os subpaths concatenados.
        assert_eq!(text.matches("<path").count(), 2);
    }

    #[test]
    fn same_color_hole_shares_one_path() {
        let outer = square(4.0);
        let hole = SubPath {
            start: Point::new(1.0, 1.0),
            segments: vec![
                Segment::Line(Point::new(3.0, 1.0)),
                Segment::Line(Point::new(3.0, 3.0)),
                Segment::Line(Point::new(1.0, 3.0)),
            ],
        };
        let shape = Shape {
            fill: [255, 255, 255],
            subpaths: vec![outer, hole],
        };
        let svg = write_svg(4, 4, None, &[shape]);
        let text = svg.as_str();
        assert_eq!(text.matches("<path").count(), 1);
        assert!(text.contains("M0 0H4V4H0ZM1 1H3V3H1Z"));
    }

    #[test]
    fn background_rect_is_painted_first() {
        let shape = Shape {
            fill: [255, 0, 0],
            subpaths: vec![square(2.0)],
        };
        let svg = write_svg(4, 4, Some([18, 27, 44]), &[shape]);
        let text = svg.as_str();
        assert!(text.contains("<rect width=\"4\" height=\"4\" fill=\"#121b2c\"/>"));
        assert!(text.find("<rect").unwrap() < text.find("<g ").unwrap());
    }

    #[test]
    fn empty_shape_emits_nothing() {
        let shape = Shape {
            fill: [0, 0, 0],
            subpaths: Vec::new(),
        };
        let svg = write_svg(2, 2, None, &[shape]);
        assert!(!svg.as_str().contains("<path"));
        assert!(!svg.as_str().contains("<g "));
    }

    #[test]
    fn cubic_separates_numbers_without_leading_space() {
        let path = SubPath {
            start: Point::new(0.0, 0.0),
            segments: vec![
                Segment::Cubic {
                    c1: Point::new(1.0, 2.0),
                    c2: Point::new(-3.0, 4.0),
                    to: Point::new(5.0, 6.0),
                },
                Segment::Line(Point::new(0.0, 0.0)),
            ],
        };
        assert_eq!(path_data(&path), "M0 0C1 2 -3 4 5 6L0 0Z");
    }
}
