//! Characters that must meet their neighbours exactly, so they are drawn as shapes and not as glyphs.
//! The tables are those of the web app's `renderer.ts`.
use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, point, px};
use std::f32::consts::FRAC_PI_2;

/// Box drawing from U+2500 on: how heavy the lines from the centre to the top, right, bottom and left
/// are. What is `-` stays a glyph.
const BOX_ARMS: &str = "0101 0202 1010 2020 - - - - - - - - 0110 0210 0120 0220 0011 0012 0021 0022 1100 1200 2100 2200 1001 1002 2001 2002 1110 1210 2110 1120 2120 2210 1220 2220 1011 1012 2011 1021 2021 2012 1022 2022 0111 0112 0211 0212 0121 0122 0221 0222 1101 1102 1201 1202 2101 2102 2201 2202 1111 1112 1211 1212 2111 1121 2121 2112 2211 1122 1221 2212 1222 2122 2221 2222 - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - 0110 0011 1001 1100 - - - 0001 1000 0100 0010 0002 2000 0200 0020 0201 1020 0102 2010";

type Corner = (f32, f32);

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Weights to the top, right, bottom and left.
    Lines([u8; 4]),
    Corner([u8; 4]),
    /// Left, top, right and bottom as parts of the cell.
    Blocks(Vec<[f32; 4]>),
    Fill(Vec<Corner>),
    Stroke(Vec<Corner>),
    Cap { from_left: bool, filled: bool },
}

pub fn of(character: char) -> Option<Shape> {
    let code = character as u32;
    let part = |eighths: u32| eighths as f32 / 8.;
    let quarters = |parts: &[usize]| Shape::Blocks(parts.iter().map(|part| [[0., 0., 0.5, 0.5], [0.5, 0., 1., 0.5], [0., 0.5, 0.5, 1.], [0.5, 0.5, 1., 1.]][*part]).collect());
    Some(match code {
        0x2500..=0x257f => {
            let arms = BOX_ARMS.split(' ').nth(code as usize - 0x2500).filter(|arms| *arms != "-")?;
            let mut weights = [0; 4];
            weights.iter_mut().zip(arms.bytes()).for_each(|(weight, digit)| *weight = digit - b'0');
            if (0x256d..=0x2570).contains(&code) { Shape::Corner(weights) } else { Shape::Lines(weights) }
        }
        0x2580 => Shape::Blocks(vec![[0., 0., 1., 0.5]]),
        0x2581..=0x2588 => Shape::Blocks(vec![[0., 1. - part(code - 0x2580), 1., 1.]]),
        0x2589..=0x258f => Shape::Blocks(vec![[0., 0., part(0x2590 - code), 1.]]),
        0x2590 => Shape::Blocks(vec![[0.5, 0., 1., 1.]]),
        0x2594 => Shape::Blocks(vec![[0., 0., 1., 0.125]]),
        0x2595 => Shape::Blocks(vec![[0.875, 0., 1., 1.]]),
        0x2596 => quarters(&[2]),
        0x2597 => quarters(&[3]),
        0x2598 => quarters(&[0]),
        0x2599 => quarters(&[0, 2, 3]),
        0x259a => quarters(&[0, 3]),
        0x259b => quarters(&[0, 1, 2]),
        0x259c => quarters(&[0, 1, 3]),
        0x259d => quarters(&[1]),
        0x259e => quarters(&[1, 2]),
        0x259f => quarters(&[1, 2, 3]),
        0xe0b0 => Shape::Fill(vec![(0., 0.), (1., 0.5), (0., 1.)]),
        0xe0b1 => Shape::Stroke(vec![(0., 0.), (1., 0.5), (0., 1.)]),
        0xe0b2 => Shape::Fill(vec![(1., 0.), (0., 0.5), (1., 1.)]),
        0xe0b3 => Shape::Stroke(vec![(1., 0.), (0., 0.5), (1., 1.)]),
        0xe0b4..=0xe0b7 => Shape::Cap { from_left: code < 0xe0b6, filled: code % 2 == 0 },
        0xe0b8 => Shape::Fill(vec![(0., 0.), (1., 1.), (0., 1.)]),
        0xe0b9 | 0xe0bf => Shape::Stroke(vec![(0., 0.), (1., 1.)]),
        0xe0ba => Shape::Fill(vec![(1., 0.), (1., 1.), (0., 1.)]),
        0xe0bb | 0xe0bd => Shape::Stroke(vec![(1., 0.), (0., 1.)]),
        0xe0bc => Shape::Fill(vec![(0., 0.), (1., 0.), (0., 1.)]),
        0xe0be => Shape::Fill(vec![(0., 0.), (1., 0.), (1., 1.)]),
        _ => return None,
    })
}

/// Draws a shape. For straight lines the bounds may span several cells.
pub fn paint(shape: &Shape, bounds: Bounds<Pixels>, cell_width: Pixels, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let (left, top, right, bottom) = (bounds.left(), bounds.top(), bounds.right(), bounds.bottom());
    let down = |value: Pixels| px((f32::from(value) * scale + 1e-3).floor() / scale);
    let up = |value: Pixels| px((f32::from(value) * scale - 1e-3).ceil() / scale);
    let place = |(x, y): &Corner| point(left + bounds.size.width * *x, top + bounds.size.height * *y);
    let mut rect = |x0: Pixels, y0: Pixels, x1: Pixels, y1: Pixels| window.paint_quad(fill(Bounds::from_corners(point(x0, y0), point(x1, y1)), color));
    // A line covers the same whole device pixels around the centre in every cell, so it goes on across them.
    let light = (f32::from(bounds.size.height) / 16.).round().max(1.);
    let band = |center: Pixels, weight: u8| {
        let width = (light * f32::from(weight) * scale).round().max(1.);
        let start = (f32::from(center) * scale - width / 2.).round();
        (px(start / scale), px((start + width) / scale))
    };
    let (middle, centre) = (top + bounds.size.height / 2., left + bounds.size.width / 2.);
    match shape {
        Shape::Blocks(blocks) => {
            for [x0, y0, x1, y1] in blocks {
                let (from, to) = (place(&(*x0, *y0)), place(&(*x1, *y1)));
                rect(down(from.x), down(from.y), up(to.x), up(to.y));
            }
        }
        Shape::Lines([north, east, south, west]) => {
            let (cell_left, cell_right) = (down(left), up(right));
            let reach = *[north, east, south, west].into_iter().max().unwrap_or(&1);
            let or = |weight: u8| if weight == 0 { reach } else { weight };
            let (vertical, horizontal) = (or(*north.max(south)), or(*east.max(west)));
            if *north > 0 && north == south {
                let (x0, x1) = band(centre, *north);
                rect(x0, top, x1, bottom);
            } else {
                if *north > 0 {
                    let (x0, x1) = band(centre, *north);
                    rect(x0, top, x1, band(middle, horizontal).1);
                }
                if *south > 0 {
                    let (x0, x1) = band(centre, *south);
                    rect(x0, band(middle, horizontal).0, x1, bottom);
                }
            }
            if *west > 0 && west == east {
                let (y0, y1) = band(middle, *west);
                rect(cell_left, y0, cell_right, y1);
            } else {
                if *west > 0 {
                    let (y0, y1) = band(middle, *west);
                    rect(cell_left, y0, band(centre, vertical).1, y1);
                }
                if *east > 0 {
                    let (y0, y1) = band(middle, *east);
                    rect(band(centre, vertical).0, y0, cell_right, y1);
                }
            }
        }
        Shape::Corner([north, east, ..]) => {
            // A quarter ring from the vertical line's edge to the horizontal line's edge.
            let ((x0, x1), (y0, y1)) = (band(centre, 1), band(middle, 1));
            let (to_right, to_top) = (*east > 0, *north > 0);
            let (outer_x, inner_x) = if to_right { (x0, x1) } else { (x1, x0) };
            let (outer_y, inner_y) = if to_top { (y1, y0) } else { (y0, y1) };
            let (edge, end) = (if to_right { up(right) } else { down(left) }, if to_top { top } else { bottom });
            let (sideways, along) = (if to_right { 1. } else { -1. }, if to_top { -1. } else { 1. });
            let (outer, inner) = (cell_width / 2. + (x1 - x0) / 2., (cell_width / 2. - (x1 - x0) / 2.).max(px(0.)));
            let mut path = PathBuilder::fill();
            path.move_to(point(outer_x, end));
            path.line_to(point(outer_x, outer_y + outer * along));
            path.curve_to(point(outer_x + outer * sideways, outer_y), point(outer_x, outer_y));
            path.line_to(point(edge, outer_y));
            path.line_to(point(edge, inner_y));
            path.line_to(point(inner_x + inner * sideways, inner_y));
            path.curve_to(point(inner_x, inner_y + inner * along), point(inner_x, inner_y));
            path.line_to(point(inner_x, end));
            path.close();
            build(path, color, window);
        }
        Shape::Fill(corners) => {
            let mut path = PathBuilder::fill();
            path.add_polygon(&corners.iter().map(place).collect::<Vec<Point<Pixels>>>(), true);
            build(path, color, window);
        }
        Shape::Stroke(corners) => {
            let mut path = PathBuilder::stroke(px(1.));
            path.add_polygon(&corners.iter().map(place).collect::<Vec<Point<Pixels>>>(), false);
            build(path, color, window);
        }
        Shape::Cap { from_left, filled } => {
            let inset = if *filled { px(0.) } else { px(0.5) };
            let base = if *from_left { left } else { right };
            let (wide, high) = ((bounds.size.width - inset) * if *from_left { 1. } else { -1. }, bounds.size.height / 2. - inset);
            // A cubic curve is this close to a quarter of an ellipse.
            let pull = 4. / 3. * (FRAC_PI_2 / 4.).tan();
            let mut path = if *filled { PathBuilder::fill() } else { PathBuilder::stroke(px(1.)) };
            path.move_to(point(base, middle - high));
            path.cubic_bezier_to(point(base + wide, middle), point(base + wide * pull, middle - high), point(base + wide, middle - high * pull));
            path.cubic_bezier_to(point(base, middle + high), point(base + wide, middle + high * pull), point(base + wide * pull, middle + high));
            if *filled {
                path.close();
            }
            build(path, color, window);
        }
    }
}

fn build(path: PathBuilder, color: Hsla, window: &mut Window) {
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}
