use super::*;

const RED: Rgba = Rgba::rgb(230, 40, 30);
const BLUE: Rgba = Rgba::rgb(20, 30, 120);

fn encode(image: &Framebuffer, mode: Mode, options: &EncodeOptions) -> CellGrid {
    let (w, h) = mode.cell_pixels();
    let mut grid = CellGrid::new(
        image.width().div_ceil(w) as u16,
        image.height().div_ceil(h) as u16,
    );
    Encoder::new().encode(image, mode, options, &mut grid);
    grid
}

fn one_cell(image: &Framebuffer, mode: Mode) -> Cell {
    encode(image, mode, &EncodeOptions::default()).cells()[0]
}

fn rgb(c: Rgba) -> Color {
    Color::Rgb(c.r, c.g, c.b)
}

/// An image of one cell of a block mode, `on` where the bit of the pattern is set.
fn block_image(mode: Mode, pattern: usize, on: Rgba, off: Rgba) -> Framebuffer {
    let (w, h) = mode.cell_pixels();
    let pixels = (0..w * h)
        .map(|i| if pattern >> i & 1 != 0 { on } else { off })
        .collect();
    Framebuffer::from_pixels(w, h, pixels).unwrap()
}

/// The colors of each sub-cell of a cell, read back from its character.
fn decode(cell: Cell, table: &[char], subcells: usize) -> Vec<Color> {
    let pattern = table.iter().position(|&c| c == cell.ch).unwrap();
    (0..subcells)
        .map(|i| {
            if pattern >> i & 1 != 0 {
                cell.style.fg
            } else {
                cell.style.bg
            }
        })
        .collect()
}

#[test]
fn every_block_pattern_is_reproduced_exactly() {
    for (mode, table) in [
        (Mode::Quadrant, &QUADRANT[..]),
        (Mode::Sextant, &SEXTANT[..]),
        (Mode::Octant, &OCTANT[..]),
    ] {
        let n = (mode.cell_pixels().0 * mode.cell_pixels().1) as usize;
        for pattern in 0..1usize << n {
            let cell = one_cell(&block_image(mode, pattern, RED, BLUE), mode);
            let seen = decode(cell, table, n);
            for (i, &color) in seen.iter().enumerate() {
                let wanted = if pattern >> i & 1 != 0 { RED } else { BLUE };
                assert_eq!(color, rgb(wanted), "{} pattern {pattern}", mode.name());
            }
        }
    }
}

#[test]
fn mosaic_reproduces_blocks_and_eighths() {
    let block = |inside: &dyn Fn(u32, u32) -> bool| {
        let pixels = (0..64)
            .map(|i| if inside(i % 8, i / 8) { RED } else { BLUE })
            .collect();
        Framebuffer::from_pixels(8, 8, pixels).unwrap()
    };
    for glyph in mosaic::glyphs(true, true) {
        if glyph.mask == 0 {
            continue;
        }
        let image = block(&|x, y| glyph.mask >> (y * 8 + x) & 1 != 0);
        let options = EncodeOptions {
            mosaic_octants: true,
            ..EncodeOptions::default()
        };
        let cell = encode(&image, Mode::Mosaic, &options).cells()[0];
        assert_eq!(cell.ch, glyph.ch, "mask {:016x}", glyph.mask);
        assert_eq!((cell.style.fg, cell.style.bg), (rgb(RED), rgb(BLUE)));
    }
    // A shape that no character has exactly still gives the two colors and the closest shape.
    // Upper half with swapped colors and lower half are the same picture: the first one is used.
    let cell = one_cell(&block(&|x, y| y >= 4 || (x < 2 && y == 3)), Mode::Mosaic);
    assert_eq!(cell.ch, '▀');
    // The two stray pixels only tint the upper color; the lower one stays pure.
    assert_eq!(cell.style.bg, rgb(RED));
}

#[test]
fn a_flat_cell_is_a_space_with_that_background() {
    let image = Framebuffer::filled(8, 8, RED);
    for mode in [
        Mode::Half,
        Mode::Quadrant,
        Mode::Sextant,
        Mode::Octant,
        Mode::Mosaic,
    ] {
        for cell in encode(&image, mode, &EncodeOptions::default()).cells() {
            // Cells past the edge of the image mix with the background.
            if cell.ch == ' ' {
                assert_eq!(cell.style.bg, rgb(RED), "{}", mode.name());
            }
        }
        assert_eq!(one_cell(&image, mode).ch, ' ', "{}", mode.name());
    }
}

#[test]
fn half_blocks_keep_both_colors() {
    let image = Framebuffer::from_pixels(1, 2, vec![RED, BLUE]).unwrap();
    let cell = one_cell(&image, Mode::Half);
    assert_eq!(
        (cell.ch, cell.style.fg, cell.style.bg),
        ('▀', rgb(RED), rgb(BLUE))
    );
}

#[test]
fn braille_dots_follow_the_bright_pixels() {
    for pattern in 1..255usize {
        let image = block_image(Mode::Braille, pattern, Rgba::WHITE, Rgba::BLACK);
        let cell = one_cell(&image, Mode::Braille);
        let dots = u32::from(cell.ch) - 0x2800;
        for i in 0..8 {
            let lit = pattern >> i & 1 != 0;
            assert_eq!(
                dots & braille_bit(i % 2, i / 2) != 0,
                lit,
                "pattern {pattern}"
            );
        }
        assert_eq!(cell.style.fg, rgb(Rgba::WHITE));
    }
    let dark = one_cell(&Framebuffer::filled(2, 4, Rgba::BLACK), Mode::Braille);
    assert_eq!(dark.ch, ' ');
    let bright = one_cell(&Framebuffer::filled(2, 4, Rgba::WHITE), Mode::Braille);
    assert_eq!(bright.ch, '⣿');
}

#[test]
fn ascii_goes_from_blank_to_dense() {
    let ramp: Vec<char> = [0, 90, 150, 255]
        .iter()
        .map(|&v| one_cell(&Framebuffer::filled(1, 1, Rgba::rgb(v, v, v)), Mode::Ascii).ch)
        .collect();
    assert_eq!(ramp[0], ' ');
    assert_eq!(ramp[3], '@');
    assert!(RAMP.iter().position(|&c| c == ramp[1]) < RAMP.iter().position(|&c| c == ramp[2]));
}

/// A colorful test picture.
fn picture(width: u32, height: u32) -> Framebuffer {
    let pixels = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            Rgba::rgb(
                (x * 255 / width.max(1)) as u8,
                (y * 255 / height.max(1)) as u8,
                ((x ^ y) * 7 % 256) as u8,
            )
        })
        .collect();
    Framebuffer::from_pixels(width, height, pixels).unwrap()
}

#[test]
fn palettes_only_use_their_colors() {
    let image = picture(64, 48);
    let custom = Arc::new(Palette::pico8());
    let cases = [
        (ColorDepth::Palette256, None),
        (ColorDepth::Ansi16, None),
        (ColorDepth::Mono, None),
        (ColorDepth::TrueColor, Some(custom.clone())),
    ];
    for (colors, palette) in cases {
        for mode in Mode::ALL {
            for dither in Dither::ALL {
                let options = EncodeOptions {
                    colors,
                    dither,
                    palette: palette.clone(),
                    ..EncodeOptions::default()
                };
                for cell in encode(&image, mode, &options).cells() {
                    for color in [cell.style.fg, cell.style.bg] {
                        let fits = match (colors, &palette, color) {
                            (_, _, Color::Default) => true,
                            (_, Some(p), Color::Rgb(r, g, b)) => {
                                p.colors().contains(&Rgba::rgb(r, g, b))
                            }
                            (ColorDepth::Palette256, None, Color::Indexed(n)) => n >= 16,
                            (ColorDepth::Ansi16, None, Color::Indexed(n)) => n < 16,
                            (ColorDepth::Mono, None, Color::Indexed(n)) => n == 0 || n == 15,
                            _ => false,
                        };
                        assert!(
                            fits,
                            "{colors:?} {} {}: {color:?}",
                            mode.name(),
                            dither.name()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn odd_sizes_do_not_panic_and_missing_pixels_are_background() {
    for mode in Mode::ALL {
        for (w, h) in [(0, 0), (1, 1), (7, 3), (17, 9)] {
            let image = picture(w, h);
            let mut grid = CellGrid::new(5, 4);
            let options = EncodeOptions {
                colors: ColorDepth::Ansi16,
                ..EncodeOptions::default()
            };
            Encoder::new().encode(&image, mode, &options, &mut grid);
            Encoder::new().encode(&image, mode, &EncodeOptions::default(), &mut grid);
        }
        let mut grid = CellGrid::new(2, 2);
        let options = EncodeOptions {
            background: RED,
            ..EncodeOptions::default()
        };
        Encoder::new().encode(&Framebuffer::new(3, 3), mode, &options, &mut grid);
        assert!(grid.cells().iter().all(|c| c.style.bg == rgb(RED)));
    }
    Encoder::new().encode(
        &picture(8, 8),
        Mode::Mosaic,
        &EncodeOptions::default(),
        &mut CellGrid::new(0, 0),
    );
}

#[test]
fn the_same_picture_always_gives_the_same_cells() {
    let image = picture(160, 96);
    let mut encoder = Encoder::new();
    for mode in Mode::ALL {
        let (w, h) = mode.cell_pixels();
        let mut first = CellGrid::new((160 / w) as u16, (96 / h) as u16);
        let mut second = first.clone();
        encoder.encode(&image, mode, &EncodeOptions::default(), &mut first);
        encoder.encode(&image, mode, &EncodeOptions::default(), &mut second);
        assert_eq!(first, second, "{}", mode.name());
    }
}
