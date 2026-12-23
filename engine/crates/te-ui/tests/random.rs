//! Random trees of every widget, at any size, with random input and changes: nothing may fail.

mod common;

use common::Screen;
use te_core::input::{Key, MouseButton, MouseKind};
use te_ui::*;

fn widget(r: &mut impl FnMut(usize) -> usize, depth: usize) -> Widget {
    let texts = [
        "",
        "a",
        "hello world",
        "漢字漢字",
        "👨\u{200d}👩\u{200d}👧 x",
        "line\nline2\n\n",
        "\t\u{1b}[31m",
        "e\u{301}\u{301}",
        "\u{200b}",
        "a very long unbroken wordwordwordwordwordword",
    ];
    let t = texts[r(texts.len())];
    let items: Vec<String> = (0..r(6))
        .map(|_| texts[r(texts.len())].to_string())
        .collect();
    let kind = if depth > 4 { 7 + r(12) } else { r(19) };
    let mut w = match kind {
        0 => Widget::panel(t),
        1 => Widget::vbox(),
        2 => Widget::hbox(),
        3 => Widget::grid(r(5) as u16),
        4 => Widget::scroll_view(),
        5 => Widget::tabs(),
        6 => Widget::dialog(t).visible(r(3) == 0),
        7 => Widget::label(t),
        8 => Widget::button(t),
        9 => Widget::checkbox(t, r(2) == 0),
        10 => Widget::slider(r(10) as f64 - 5.0, r(100) as f64, r(50) as f64),
        11 => Widget::text_input(t),
        12 => Widget::text_area(t).wrap(r(2) == 0),
        13 => Widget::list(items.clone()),
        14 => Widget::menu(items.clone()),
        15 => Widget::table(items.clone(), (0..r(8)).map(|_| items.clone()).collect()),
        16 => Widget::progress_bar(r(10) as f64 / 7.0),
        17 => Widget::image_view(te_gfx::Framebuffer::filled(
            r(40) as u32,
            r(30) as u32,
            te_gfx::Rgba::WHITE,
        )),
        _ => Widget::web_view(t),
    };
    if r(4) == 0 {
        w = w.width(r(60) as u16);
    }
    if r(4) == 0 {
        w = w.height(r(30) as u16);
    }
    if r(5) == 0 {
        w = w.width(Size::Percent(r(300) as f32 - 50.0));
    }
    if r(4) == 0 {
        w = w.grow(r(3) as f32);
    }
    if r(8) == 0 {
        w = w.padding(r(5) as u16).margin(r(3) as u16);
    }
    if r(8) == 0 {
        w = w.border(Border::None);
    }
    if r(10) == 0 {
        w = w.align(Align::Center).justify(Align::End);
    }
    if r(12) == 0 {
        w = w.enabled(false);
    }
    if r(10) == 0 {
        w = w.shortcut("x");
    }
    if depth < 6 && (kind < 7) {
        for _ in 0..r(4) {
            let c = widget(r, depth + 1);
            w = if kind == 5 { w.tab(t, c) } else { w.child(c) };
        }
    }
    w
}

fn all(ui: &Ui) -> Vec<WidgetId> {
    let mut out = vec![ui.root()];
    let mut i = 0;
    while i < out.len() {
        let c = ui.children(out[i]);
        out.extend(c);
        i += 1;
    }
    out
}

#[test]
fn random_trees_and_input_never_fail() {
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut round = 0;
    while round < 300 {
        round += 1;
        let this = seed;
        let mut r = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut s = Screen::new(r(100) as u16, r(40) as u16);
            let root = s.ui.root();
            for _ in 0..1 + r(5) {
                let w = widget(&mut r, 0);
                s.ui.add(root, w);
            }
            let keys = [
                Key::Tab,
                Key::Enter,
                Key::Esc,
                Key::Up,
                Key::Down,
                Key::Left,
                Key::Right,
                Key::Home,
                Key::End,
                Key::PageUp,
                Key::PageDown,
                Key::Backspace,
                Key::Delete,
                Key::Char(' '),
                Key::Char('a'),
                Key::Char('x'),
                Key::Char('漢'),
                Key::Char('\u{301}'),
            ];
            let mouse = [
                MouseKind::Down(MouseButton::Left),
                MouseKind::Up(MouseButton::Left),
                MouseKind::Moved,
                MouseKind::WheelUp,
                MouseKind::WheelDown,
                MouseKind::Down(MouseButton::Right),
            ];
            for _ in 0..200 {
                match r(9) {
                    0 => {
                        s.key(keys[r(keys.len())]);
                    }
                    1 => {
                        s.shift(keys[r(keys.len())]);
                    }
                    2 => {
                        s.ctrl(['a', 'x', 'v'][r(3)]);
                    }
                    3 | 4 => {
                        let (x, y) = (r(100) as i32, r(40) as i32);
                        s.mouse(x, y, mouse[r(mouse.len())]);
                    }
                    5 => {
                        s.draw();
                    }
                    6 => {
                        s.typed(["q", "漢", "\u{301}", "👩", "\u{200d}"][r(5)]);
                    }
                    7 => {
                        let ids = all(&s.ui);
                        let id = ids[r(ids.len())];
                        match r(8) {
                            0 => s.ui.remove(id),
                            1 => {
                                let w = widget(&mut r, 2);
                                s.ui.add(id, w);
                            }
                            2 => {
                                let v = s.ui.is_visible(id);
                                s.ui.set_visible(id, !v);
                            }
                            3 => s.ui.set_selected(id, Some(r(20))),
                            4 => s.ui.set_text(id, "new 漢 text"),
                            5 => s.ui.set_focus(Some(id)),
                            6 => s.ui.set_items(id, (0..r(30)).map(|n| n.to_string())),
                            _ => s.ui.set_number(id, r(100) as f64 - 20.0),
                        }
                    }
                    _ => {
                        if r(5) == 0 {
                            s.grid = te_core::cell::CellGrid::new(r(100) as u16, r(40) as u16);
                        }
                    }
                }
                s.events();
            }
            s.draw();
        }));
        assert!(result.is_ok(), "round {round} seed {this:#x}");
    }
}
