//! Keyboard and mouse navigation, dialogs, scrolling and wide characters.

mod common;

use common::Screen;
use te_core::cell::{CONTINUATION, Color};
use te_core::input::{Event, Key, MouseButton, MouseKind};
use te_ui::{Align, Theme, UiEvent, Value, Widget, WidgetId};

/// The options menu of docs/API.md §10.
fn options(screen: &mut Screen) -> [WidgetId; 4] {
    let ui = &mut screen.ui;
    let panel = ui.add(
        ui.root(),
        Widget::panel("Options").children([Widget::vbox().gap(1).children([
            Widget::label("Volume"),
            Widget::slider(0.0, 100.0, 80.0).name("volume"),
            Widget::checkbox("Fullscreen", true).name("full"),
            Widget::hbox().gap(1).children([
                Widget::button("Save").name("save"),
                Widget::button("Quit").name("quit"),
            ]),
        ])]),
    );
    ["volume", "full", "save", "quit"].map(|name| ui.find_in(panel, name).unwrap())
}

#[test]
fn tab_goes_round_every_widget_both_ways() {
    let mut s = Screen::new(30, 12);
    let [volume, full, save, quit] = options(&mut s);
    s.draw();
    assert_eq!(s.ui.focus(), Some(volume), "the first one has the focus");
    for expected in [full, save, quit, volume] {
        assert!(s.key(Key::Tab));
        assert_eq!(s.ui.focus(), Some(expected));
    }
    for expected in [quit, save, full] {
        assert!(s.shift(Key::Tab));
        assert_eq!(s.ui.focus(), Some(expected));
    }
}

#[test]
fn arrows_move_between_widgets_and_change_the_slider() {
    let mut s = Screen::new(30, 12);
    let [volume, full, save, quit] = options(&mut s);
    s.draw();
    assert!(s.key(Key::Right));
    assert_eq!(s.ui.number(volume), Some(81.0));
    s.key(Key::Left);
    s.key(Key::Left);
    s.key(Key::PageDown);
    assert_eq!(s.ui.number(volume), Some(69.0));
    assert_eq!(s.events(), vec![UiEvent::Change(volume); 4]);
    s.key(Key::Down);
    assert_eq!(s.ui.focus(), Some(full));
    s.key(Key::Down);
    assert_eq!(s.ui.focus(), Some(save));
    s.key(Key::Right);
    assert_eq!(s.ui.focus(), Some(quit));
    assert!(!s.key(Key::Right), "nothing further: the key is free");
    s.key(Key::Left);
    s.key(Key::Up);
    assert_eq!(s.ui.focus(), Some(full));
    s.key(Key::Char(' '));
    assert_eq!(s.ui.checked(full), Some(false));
    s.key(Key::Enter);
    assert_eq!(s.ui.value(full), Some(Value::Bool(true)));
    s.key(Key::Down);
    s.key(Key::Enter);
    assert_eq!(
        s.events(),
        [
            UiEvent::Change(full),
            UiEvent::Change(full),
            UiEvent::Click(save)
        ]
    );
}

#[test]
fn the_mouse_clicks_drags_hovers_and_wheels() {
    let mut s = Screen::new(30, 12);
    let [volume, full, save, quit] = options(&mut s);
    s.click_on(save);
    assert_eq!(s.events(), [UiEvent::Click(save)]);
    assert_eq!(s.ui.focus(), Some(save));
    s.click_on(full);
    assert_eq!(s.ui.checked(full), Some(false));
    s.events();

    // A press that ends somewhere else does nothing.
    let (a, b) = (s.ui.rect(save), s.ui.rect(quit));
    s.mouse(a.x + 1, a.y, MouseKind::Down(MouseButton::Left));
    s.mouse(b.x + 1, b.y, MouseKind::Moved);
    s.mouse(b.x + 1, b.y, MouseKind::Up(MouseButton::Left));
    assert_eq!(s.events(), []);

    // Hovering a button shows it.
    s.mouse(b.x + 1, b.y, MouseKind::Moved);
    assert_eq!(s.ui.hovered(), Some(quit));
    let hover = s.ui.theme().hover.bg;
    let cell = |s: &mut Screen| s.draw().get(b.x as u16, b.y as u16).unwrap().style.bg;
    assert_eq!(cell(&mut s), hover);
    s.mouse(0, 11, MouseKind::Moved);
    assert_ne!(cell(&mut s), hover);

    // Dragging the slider, even past its ends.
    let r = s.ui.rect(volume);
    s.mouse(r.x, r.y, MouseKind::Down(MouseButton::Left));
    assert_eq!(s.ui.number(volume), Some(0.0));
    s.mouse(29, r.y + 2, MouseKind::Moved);
    assert_eq!(s.ui.number(volume), Some(100.0));
    s.mouse(29, r.y + 2, MouseKind::Up(MouseButton::Left));
    s.mouse(r.x + 2, r.y, MouseKind::WheelDown);
    assert_eq!(s.ui.number(volume), Some(99.0));
    assert!(s.click(1, 1), "a click on the panel is the interface's");
    assert!(!s.click(1, 11), "a click outside it is not");
}

#[test]
fn text_is_typed_selected_cut_and_pasted() {
    let mut s = Screen::new(20, 6);
    let root = s.ui.root();
    let field = s.ui.add(root, Widget::text_input("").placeholder("Name"));
    assert_eq!(s.row(0).trim_end(), "Name");
    s.typed("Ñu 漢字 q");
    assert_eq!(s.ui.text(field), Some("Ñu 漢字 q"));
    assert_eq!(s.row(0).trim_end(), "Ñu 漢字 q");
    s.events();
    s.key(Key::Enter);
    assert_eq!(s.events(), [UiEvent::Submit(field)]);
    s.shift(Key::Home);
    s.ctrl('x');
    assert_eq!(
        (s.ui.text(field), s.ui.clipboard()),
        (Some(""), "Ñu 漢字 q")
    );
    s.ctrl('v');
    s.ctrl('v');
    assert_eq!(s.ui.text(field), Some("Ñu 漢字 qÑu 漢字 q"));
    // The view follows the cursor in a field too narrow for its text.
    s.typed("!!!!!!!!");
    assert!(s.row(0).contains("q!!!!!!!!"), "{:?}", s.row(0));
    s.key(Key::Home);
    assert!(s.row(0).starts_with("Ñu 漢字"), "{:?}", s.row(0));
    // A click puts the cursor between the letters.
    s.click(4, 0);
    s.typed("-");
    assert!(s.ui.text(field).unwrap().starts_with("Ñu -漢字"));
}

#[test]
fn a_text_area_scrolls_and_takes_the_arrows() {
    let mut s = Screen::new(20, 8);
    let root = s.ui.root();
    let area = s.ui.add(root, Widget::text_area("").height(3));
    let button = s.ui.add(root, Widget::button("OK"));
    s.draw();
    for n in 1..=5 {
        s.typed(&format!("line {n}"));
        if n < 5 {
            s.key(Key::Enter);
        }
    }
    assert!(s.row(0).starts_with("line 3"), "{}", s.text());
    for _ in 0..4 {
        s.key(Key::Up);
    }
    assert!(s.row(0).starts_with("line 1"), "{}", s.text());
    assert_eq!(s.ui.focus(), Some(area), "up at the top stays in the text");
    s.mouse(2, 1, MouseKind::WheelDown);
    assert!(s.row(0).starts_with("line 3"), "{}", s.text());
    s.mouse(2, 1, MouseKind::WheelUp);
    assert!(s.row(0).starts_with("line 1"), "{}", s.text());
    s.key(Key::Tab);
    assert_eq!(s.ui.focus(), Some(button));
}

#[test]
fn a_text_area_that_indents_keeps_tab_and_shift_tab_leaves_it() {
    let mut s = Screen::new(20, 8);
    let root = s.ui.root();
    let area =
        s.ui.add(root, Widget::text_area("").tab_indents(true).height(3));
    let save = s.ui.add(root, Widget::button("Save"));
    let other = s.ui.add(root, Widget::text_area("").height(2));
    s.draw();
    // A pasted line, as keys: its tabs and Enter stay in the text and press nothing.
    s.typed("if x:");
    s.key(Key::Enter);
    assert!(s.key(Key::Tab));
    assert!(s.key(Key::Tab));
    s.typed("y()");
    s.key(Key::Enter);
    assert_eq!(s.ui.focus(), Some(area));
    assert_eq!(s.ui.text(area), Some("if x:\n        y()\n"));
    assert!(s.events().iter().all(|e| *e == UiEvent::Change(area)));
    assert!(s.shift(Key::Tab));
    assert_eq!(s.ui.focus(), Some(other), "back round to the last one");
    // Other text areas are as they were: Tab moves on.
    assert!(s.key(Key::Tab));
    assert_eq!(s.ui.focus(), Some(area));
    s.ui.set_tab_indents(area, false);
    assert!(s.key(Key::Tab));
    assert_eq!(s.ui.focus(), Some(save));
}

#[test]
fn a_list_selects_scrolls_and_activates() {
    let mut s = Screen::new(20, 8);
    let root = s.ui.root();
    let items: Vec<String> = (0..10).map(|n| format!("item {n}")).collect();
    let list = s.ui.add(root, Widget::list(items).height(4).name("list"));
    let button = s.ui.add(root, Widget::button("OK"));
    s.draw();
    s.key(Key::Down);
    assert_eq!(s.ui.selected(list), Some(1));
    s.key(Key::End);
    assert!(s.row(3).contains("item 9"), "{}", s.text());
    s.key(Key::Enter);
    assert_eq!(
        s.events(),
        [
            UiEvent::Select(list, 1),
            UiEvent::Select(list, 9),
            UiEvent::Activate(list, 9)
        ]
    );
    s.key(Key::Down);
    assert_eq!(
        s.ui.focus(),
        Some(button),
        "down at the end leaves the list"
    );
    s.mouse(3, 1, MouseKind::WheelUp);
    assert!(s.row(0).contains("item 3"), "{}", s.text());
    assert_eq!(s.ui.selected(list), Some(9), "the wheel does not select");
    s.click(3, 1);
    s.click(3, 1);
    assert_eq!(
        s.events(),
        [UiEvent::Select(list, 4), UiEvent::Activate(list, 4)]
    );
    s.ui.set_items(list, ["only"]);
    assert_eq!(s.ui.selected(list), Some(0));
    s.ui.set_items(list, Vec::<String>::new());
    assert_eq!(s.ui.selected(list), None);
    s.draw();
    assert_eq!(s.ui.focus(), Some(button), "an empty list has no focus");
}

#[test]
fn a_dialog_takes_the_keyboard_and_mouse_until_it_closes() {
    let mut s = Screen::new(30, 10);
    let root = s.ui.root();
    let below = s.ui.add(root, Widget::button("Below").name("below"));
    s.ui.add_shortcut("ctrl+s", "save");
    s.draw();
    let dialog = s.ui.add(
        root,
        Widget::dialog("Sure?")
            .children([Widget::hbox()
                .gap(1)
                .children([Widget::button("Yes").name("yes"), Widget::button("No")])])
            .visible(false),
    );
    s.draw();
    assert_eq!(s.ui.focus(), Some(below));
    s.ui.set_visible(dialog, true);
    s.draw();
    let yes = s.ui.find("yes").unwrap();
    assert_eq!(s.ui.focus(), Some(yes));
    let r = s.ui.rect(dialog);
    // In the middle, to the nearest cell.
    assert!((r.x - (30 - r.right())).abs() <= 1, "{r:?}");
    assert!((r.y - (10 - r.bottom())).abs() <= 1, "{r:?}");
    s.key(Key::Tab);
    s.key(Key::Tab);
    assert_eq!(s.ui.focus(), Some(yes), "Tab stays inside");
    assert!(s.ctrl('s'), "nothing gets through");
    assert!(s.click(1, 0), "not even the mouse");
    assert_eq!(s.events(), []);
    assert!(s.key(Key::Esc));
    assert_eq!(s.events(), [UiEvent::Close(dialog)]);
    s.draw();
    assert_eq!(s.ui.focus(), Some(below), "the focus comes back");
    s.ctrl('s');
    assert_eq!(s.events(), [UiEvent::Shortcut("save".into())]);
}

#[test]
fn shortcuts_do_not_steal_letters_from_text_fields() {
    let mut s = Screen::new(30, 6);
    let root = s.ui.root();
    let quit = s.ui.add(root, Widget::button("Quit").shortcut("q"));
    let field = s.ui.add(root, Widget::text_input(""));
    let full =
        s.ui.add(root, Widget::checkbox("Full", false).shortcut("f2"));
    s.ui.add_shortcut("h", "help");
    assert!(!s.ui.add_shortcut("ctrl+banana", "x"));
    s.draw();
    s.key(Key::Char('q'));
    s.key(Key::Char('h'));
    assert_eq!(
        s.events(),
        [UiEvent::Click(quit), UiEvent::Shortcut("help".into())]
    );
    s.key(Key::Tab);
    s.typed("qh");
    assert_eq!(s.ui.text(field), Some("qh"));
    s.events();
    s.key(Key::F(2));
    assert_eq!(s.events(), [UiEvent::Change(full)]);
    s.ui.set_enabled(full, false);
    s.key(Key::F(2));
    assert_eq!(s.events(), []);
}

#[test]
fn a_menu_goes_round_and_closes_with_esc() {
    let mut s = Screen::new(30, 10);
    let root = s.ui.root();
    let menu = s.ui.add(
        root,
        Widget::menu([("Resume", "Esc"), ("Options", ""), ("Quit", "Q")])
            .border(te_ui::Border::Double),
    );
    s.draw();
    s.key(Key::Up);
    assert_eq!(s.ui.selected(menu), Some(2));
    s.key(Key::Down);
    assert_eq!(s.ui.selected(menu), Some(0));
    s.mouse(5, 2, MouseKind::Moved);
    assert_eq!(s.ui.selected(menu), Some(1));
    s.click(5, 3);
    s.key(Key::Esc);
    assert_eq!(
        s.events(),
        [UiEvent::Activate(menu, 2), UiEvent::Close(menu)]
    );
}

#[test]
fn tabs_show_one_page_at_a_time() {
    let mut s = Screen::new(30, 8);
    let root = s.ui.root();
    let tabs = s.ui.add(
        root,
        Widget::tabs()
            .tab("Sound", Widget::button("Mute").name("mute"))
            .tab("Video", Widget::button("Full").name("full")),
    );
    let (mute, full) = (s.ui.find("mute").unwrap(), s.ui.find("full").unwrap());
    assert!(s.text().contains("Mute") && !s.text().contains("[ Full"));
    s.key(Key::Right);
    assert_eq!(s.ui.selected(tabs), Some(1));
    assert!(s.text().contains("Full") && !s.text().contains("Mute"));
    s.key(Key::Down);
    assert_eq!(s.ui.focus(), Some(full));
    s.click(1, 0);
    assert_eq!(s.ui.selected(tabs), Some(0));
    assert!(s.ui.rect(full).is_empty() && !s.ui.rect(mute).is_empty());
}

#[test]
fn a_scroll_view_follows_the_focus_and_the_wheel() {
    let mut s = Screen::new(20, 8);
    let root = s.ui.root();
    let view = s.ui.add(
        root,
        Widget::scroll_view()
            .height(3)
            .children((0..9).map(|n| Widget::button(format!("b{n}")).name(format!("b{n}")))),
    );
    s.draw();
    for _ in 0..5 {
        s.key(Key::Tab);
    }
    assert_eq!(s.ui.focus(), s.ui.find("b5"));
    assert!(s.row(2).contains("b5"), "{}", s.text());
    s.mouse(3, 1, MouseKind::WheelUp);
    assert!(s.row(0).contains("b0"), "{}", s.text());
    for _ in 0..9 {
        s.mouse(3, 1, MouseKind::WheelDown);
    }
    assert!(s.row(2).contains("b8"), "{}", s.text());
    assert_eq!(s.ui.rect(view).h, 3);
    assert_eq!(s.row(3).trim(), "", "nothing is drawn below the view");
}

/// Emoji and ideographs take two columns, and what follows stays in line.
#[test]
fn emoji_and_cjk_keep_borders_and_columns_aligned() {
    let names = [
        "plain ascii",
        "漢字かなカナ 한글",
        "🎮 game 🐍",
        "👨\u{200d}👩\u{200d}👧 family 👍\u{1f3fd}",
        "e\u{301}l café",
        "a very long name 漢字漢字漢字漢字漢字漢字",
        "ｆｕｌｌ ｗｉｄｔｈ",
    ];
    for width in 6..40u16 {
        let mut s = Screen::new(width, 14);
        s.ui.set_theme(Theme::mono());
        let root = s.ui.root();
        s.ui.add(
            root,
            Widget::panel("漢字 🎮 title").child(Widget::list(names)),
        );
        let grid = s.draw().clone();
        for y in 1..8 {
            let edge = grid.get(width - 1, y).unwrap().ch;
            assert_eq!(edge, '│', "width {width}, row {y}:\n{}", s.text());
            assert_eq!(grid.get(0, y).unwrap().ch, '│');
        }
        // Every wide character has its second half.
        for (i, cell) in grid.cells().iter().enumerate() {
            if te_core::cell::char_width(cell.ch) == 2 && cell.ch != CONTINUATION {
                assert_eq!(grid.cells()[i + 1].ch, CONTINUATION);
            }
        }
    }
}

#[test]
fn centred_text_counts_cells_not_bytes() {
    let mut s = Screen::new(12, 3);
    let root = s.ui.root();
    s.ui.add(root, Widget::label("漢字").text_align(Align::Center));
    s.ui.add(root, Widget::label("abcd").text_align(Align::End));
    let grid = s.draw();
    assert_eq!(grid.get(4, 0).unwrap().ch, '漢');
    assert_eq!(grid.get(6, 0).unwrap().ch, '字');
    assert_eq!(grid.get(8, 1).unwrap().ch, 'a');
}

#[test]
fn labels_let_the_game_show_behind_and_panels_cover_it() {
    let mut s = Screen::new(20, 6);
    let root = s.ui.root();
    s.ui.add(root, Widget::label("score"));
    s.ui.add(root, Widget::panel("P").width(10).height(3));
    let blue = Color::Rgb(0, 0, 200);
    let style = te_core::cell::Style {
        bg: blue,
        ..Default::default()
    };
    for y in 0..6 {
        s.grid.put_text(0, y, "....................", style);
    }
    s.ui.draw(&mut s.grid);
    assert_eq!(s.grid.get(0, 0).unwrap().style.bg, blue);
    assert_eq!(s.grid.get(10, 0).unwrap().ch, '.');
    assert_eq!(s.grid.get(2, 2).unwrap().ch, ' ');
    assert_eq!(s.grid.get(2, 2).unwrap().style.bg, s.ui.theme().panel.bg);
}

#[test]
fn removed_widgets_are_gone_and_their_ids_are_not_reused() {
    let mut s = Screen::new(20, 6);
    let [volume, full, ..] = options(&mut s);
    s.draw();
    let parent = s.ui.parent(volume).unwrap();
    s.ui.remove(volume);
    assert!(!s.ui.exists(volume) && s.ui.value(volume).is_none());
    let added = s.ui.add(parent, Widget::label("new"));
    assert_ne!(added, volume);
    assert!(s.ui.rect(volume).is_empty());
    s.draw();
    assert_eq!(s.ui.focus(), Some(full));
    let root = s.ui.root();
    s.ui.remove(root);
    assert!(s.ui.exists(root), "the root stays");
    s.ui.clear_children(root);
    assert!(!s.ui.exists(full) && !s.ui.exists(added));
    assert_eq!(s.text().trim(), "");
    s.key(Key::Tab);
    assert_eq!(s.ui.focus(), None);
}

/// No size, shape or input makes it fail.
#[test]
fn random_input_on_every_widget_at_any_size() {
    let everything = || {
        Widget::scroll_view().grow(1.0).children([
            Widget::panel("All 漢").children([
                Widget::grid(3).children([
                    Widget::label("a long label 🎮 that wraps over lines"),
                    Widget::button("Button"),
                    Widget::checkbox("Check", false),
                ]),
                Widget::slider(-1.0, 1.0, 0.0),
                Widget::text_input("text 漢字"),
                Widget::text_area("one\ntwo 👨\u{200d}👩\u{200d}👧"),
                Widget::list(["a", "b", "c"]),
                Widget::menu(["x", "y"]),
                Widget::table(["name", "n"], vec![vec!["漢字".into(), "1".into()]; 4]),
                Widget::tabs()
                    .tab("one", Widget::progress_bar(0.4))
                    .tab("two", Widget::web_view("https://example.org")),
                Widget::image_view(te_gfx::Framebuffer::filled(
                    9,
                    7,
                    te_gfx::Rgba::rgb(200, 10, 10),
                )),
            ]),
            Widget::dialog("D")
                .child(Widget::button("close"))
                .visible(false),
        ])
    };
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
        Key::Char('漢'),
    ];
    let mouse = [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
        MouseKind::Moved,
        MouseKind::WheelUp,
        MouseKind::WheelDown,
    ];
    let mut s = Screen::new(40, 20);
    let root = s.ui.root();
    s.ui.add(root, everything());
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for step in 0..6000 {
        if step % 200 == 0 {
            let (w, h) = (random(60) as u16, random(30) as u16);
            s.grid = te_core::cell::CellGrid::new(w, h);
        }
        if step % 700 == 0 {
            let all = s.ui.children(s.ui.root());
            let mut todo = all;
            while let Some(id) = todo.pop() {
                todo.extend(s.ui.children(id));
                if s.ui.text(id) == Some("D") {
                    s.ui.set_visible(id, true);
                }
            }
        }
        match random(4) {
            0 => {
                s.key(keys[random(keys.len())]);
            }
            1 => {
                s.shift(keys[random(keys.len())]);
            }
            2 => {
                let (x, y) = (random(60) as i32, random(30) as i32);
                s.mouse(x, y, mouse[random(mouse.len())]);
            }
            _ => {
                s.draw();
            }
        }
        s.events();
    }
}

#[test]
fn the_focus_comes_back_when_the_program_opens_a_dialog() {
    let mut s = Screen::new(30, 10);
    let root = s.ui.root();
    s.ui.add(root, Widget::button("first"));
    let second = s.ui.add(root, Widget::button("second"));
    let dialog = s.ui.add(
        root,
        Widget::dialog("D")
            .child(Widget::button("ok").name("ok"))
            .visible(false),
    );
    s.ui.set_focus(Some(second));
    s.draw();
    let ok = s.ui.find("ok").unwrap();
    s.ui.set_visible(dialog, true);
    s.ui.set_focus(Some(ok));
    s.draw();
    assert_eq!(s.ui.focus(), Some(ok));
    s.ui.set_visible(dialog, false);
    s.draw();
    assert_eq!(s.ui.focus(), Some(second));

    // Unless the program says where it goes.
    s.ui.set_visible(dialog, true);
    s.draw();
    s.ui.set_visible(dialog, false);
    s.ui.set_focus(None);
    s.ui.set_auto_focus(false);
    s.draw();
    assert_eq!(s.ui.focus(), None);
}

#[test]
fn what_does_not_fit_on_the_screen_has_no_focus() {
    let mut s = Screen::new(20, 3);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::vbox().children((0..9).map(|n| Widget::button(format!("b{n}")))),
    );
    s.draw();
    for _ in 0..12 {
        s.key(Key::Tab);
        let at = s.ui.focus().unwrap();
        assert!(s.ui.rect(at).y < 3, "{:?}", s.ui.rect(at));
    }
}

#[test]
fn very_deep_nesting_neither_overflows_nor_takes_long() {
    let mut widget = Widget::button("deep");
    for _ in 0..2000 {
        widget = Widget::hbox().child(widget);
    }
    let mut s = Screen::new(40, 10);
    let root = s.ui.root();
    let top = s.ui.add(root, widget);
    s.ui.add(root, Widget::button("near"));
    assert!(s.text().contains("near") && !s.text().contains("deep"));
    s.ui.remove(top);
    s.draw();

    // As deep as is shown.
    let mut widget = Widget::button("deep");
    for n in 0..40 {
        widget = if n % 2 == 0 {
            Widget::panel("").grow(1.0).child(widget)
        } else {
            Widget::hbox().grow(1.0).child(widget)
        };
    }
    let mut s = Screen::new(120, 60);
    let root = s.ui.root();
    s.ui.add(root, widget);
    let start = std::time::Instant::now();
    assert!(s.text().contains("deep"), "{}", s.text());
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

/// A long text is wrapped once, not on every frame.
#[test]
fn a_long_note_is_quick_to_draw_and_type_in() {
    let text = "some words 漢字 and more of them\n".repeat(20_000);
    let mut s = Screen::new(100, 30);
    let root = s.ui.root();
    let area = s.ui.add(root, Widget::text_area(&text).grow(1.0));
    s.draw();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        s.draw();
    }
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    s.ctrl('a');
    s.typed("x");
    assert_eq!(s.ui.text(area), Some("x"));
}

#[test]
fn scroll_bars_can_be_clicked_and_dragged() {
    let mut s = Screen::new(20, 12);
    let root = s.ui.root();
    let items: Vec<String> = (0..50).map(|n| format!("item {n}")).collect();
    s.ui.add(root, Widget::list(items).height(4).name("list"));
    s.ui.add(
        root,
        Widget::text_area(&"word\n".repeat(30))
            .height(4)
            .name("area"),
    );
    s.ui.add(
        root,
        Widget::scroll_view()
            .height(4)
            .children((0..30).map(|n| Widget::label(format!("row {n}")))),
    );
    s.draw();
    for (top, last) in [(0, "item 49"), (4, "word"), (8, "row 29")] {
        s.mouse(19, top, MouseKind::Down(MouseButton::Left));
        s.mouse(3, top + 9, MouseKind::Moved);
        assert!(s.text().contains(last), "{}", s.text());
        s.mouse(3, top - 9, MouseKind::Moved);
        s.mouse(3, top, MouseKind::Up(MouseButton::Left));
    }
    assert!(s.row(0).contains("item 0") && s.row(8).contains("row 0"));
    assert_eq!(s.events(), [], "scrolling selects nothing");
}

/// A terminal hands over what was typed before the first frame was drawn.
#[test]
fn keys_work_before_the_first_draw() {
    let mut ui = te_ui::Ui::new();
    let root = ui.root();
    ui.add(root, Widget::button("first"));
    let field = ui.add(root, Widget::text_input(""));
    ui.set_focus(Some(field));
    ui.handle(&te_core::input::Event::Key(
        te_core::input::KeyEvent::press(Key::Char('a')),
    ));
    assert_eq!(ui.text(field), Some("a"));
}

#[test]
fn small_screens_borderless_titles_and_odd_values() {
    let mut s = Screen::new(20, 8);
    let root = s.ui.root();
    let panel = s.ui.add(
        root,
        Widget::panel("Title")
            .border(te_ui::Border::None)
            .child(Widget::label("inside")),
    );
    assert_eq!(s.row(0).trim(), "Title");
    assert_eq!(s.row(1).trim(), "inside");
    s.ui.remove(panel);

    let field = s.ui.add(root, Widget::text_input("").width(8));
    s.draw();
    s.typed("abcdefghij");
    assert_eq!(s.row(0).trim_end(), "defghij");
    for _ in 0..6 {
        s.key(Key::Backspace);
    }
    assert_eq!(s.row(0).trim_end(), "abcd", "it scrolls back");
    s.ui.remove(field);
    assert_eq!(s.ui.focus(), None);

    let bar = s.ui.add(root, Widget::progress_bar(f64::NAN));
    assert_eq!(s.ui.number(bar), Some(0.0));

    let dialog = s.ui.add(
        root,
        Widget::dialog("Big")
            .width(50)
            .height(30)
            .child(Widget::button("ok")),
    );
    s.draw();
    let r = s.ui.rect(dialog);
    assert_eq!((r.x, r.y, r.w, r.h), (0, 0, 20, 8));
}

#[test]
fn a_picture_is_drawn_again_when_it_changes() {
    let mut s = Screen::new(10, 4);
    let root = s.ui.root();
    let red = te_gfx::Framebuffer::filled(4, 4, te_gfx::Rgba::rgb(200, 0, 0));
    let blue = te_gfx::Framebuffer::filled(4, 4, te_gfx::Rgba::rgb(0, 0, 200));
    let view = s.ui.add(root, Widget::image_view(red));
    let color = |s: &mut Screen| {
        let grid = s.draw();
        grid.cells()
            .iter()
            .map(|c| c.style.bg)
            .find(|&c| c != Color::Default)
    };
    assert_eq!(color(&mut s), Some(Color::Rgb(200, 0, 0)));
    s.ui.set_image(view, blue);
    assert_eq!(color(&mut s), Some(Color::Rgb(0, 0, 200)));
}

#[test]
fn arrows_reach_the_text_below_the_last_control_of_a_scroll_view() {
    let mut s = Screen::new(20, 6);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::scroll_view().height(3).children(
            std::iter::once(Widget::button("top"))
                .chain((0..6).map(|n| Widget::label(format!("text {n}")))),
        ),
    );
    s.draw();
    for _ in 0..4 {
        assert!(s.key(Key::Down));
    }
    assert!(s.row(2).contains("text 5"), "{}", s.text());
    assert!(!s.key(Key::Down), "at the end the key is free");
    s.key(Key::PageUp);
    assert!(s.row(0).contains("text 0"), "{}", s.text());
}

#[test]
fn empty_space_beside_a_control_does_nothing() {
    let mut s = Screen::new(30, 5);
    let root = s.ui.root();
    let check = s.ui.add(root, Widget::checkbox("On", false));
    let slider = s.ui.add(root, Widget::slider(0.0, 100.0, 50.0));
    s.ui.add(root, Widget::label("Score"));
    s.draw();
    assert!(!s.click(20, 0), "right of the label of the check box");
    assert_eq!(s.ui.checked(check), Some(false));
    s.click(5, 0);
    assert_eq!(s.ui.checked(check), Some(true));
    s.click(28, 1);
    assert_eq!(s.ui.number(slider), Some(50.0), "on the number");
    assert!(!s.click(1, 2), "text over a game lets the click through");
}

#[test]
fn pasted_text_goes_into_the_field_and_presses_no_keys() {
    let paste = |s: &mut Screen, text: &str| s.ui.handle(&Event::Paste(text.into()));
    let mut s = Screen::new(30, 12);
    let ui = &mut s.ui;
    let root = ui.root();
    let line = ui.add(root, Widget::text_input(""));
    let lines = ui.add(root, Widget::text_area("").height(4));
    let ok = ui.add(root, Widget::button("OK").shortcut("o"));
    s.draw();
    assert_eq!(s.ui.focus(), Some(line));
    // A Tab stays text, a line break sends nothing and a letter is no shortcut.
    assert!(paste(&mut s, "o\tb\n"));
    assert_eq!(s.ui.focus(), Some(line));
    assert_eq!(s.ui.value(line), Some(Value::Text("o    b ".into())));
    assert_eq!(s.events(), [UiEvent::Change(line)]);

    s.key(Key::Tab);
    assert!(paste(&mut s, "one\ntwo"));
    assert_eq!(s.ui.value(lines), Some(Value::Text("one\ntwo".into())));
    assert_eq!(s.events(), [UiEvent::Change(lines)]);

    // What has no use for text leaves it to the program.
    s.key(Key::Tab);
    assert_eq!(s.ui.focus(), Some(ok));
    assert!(!paste(&mut s, "o "));
    assert_eq!(s.ui.focus(), Some(ok));
    assert_eq!(s.events(), []);
}
