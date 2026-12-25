//! Edge cases: dialogs, scrolling, input shared with a game and hostile sizes.

mod common;

use common::Screen;
use te_core::cell::{Attrs, CellGrid};
use te_core::input::{Event, Key, KeyEvent, MouseButton, MouseKind};
use te_ui::{Align, Border, Size, Theme, UiEvent, Widget, WidgetId};

fn named(s: &Screen, name: &str) -> WidgetId {
    s.ui.find(name).expect("in the tree")
}

#[test]
fn the_dialog_shown_last_is_on_top() {
    let mut s = Screen::new(40, 10);
    let root = s.ui.root();
    let confirm = s.ui.add(
        root,
        Widget::dialog("Confirm")
            .visible(false)
            .child(Widget::button("Yes").name("yes")),
    );
    let settings = s.ui.add(
        root,
        Widget::dialog("Settings")
            .visible(false)
            .width(30)
            .height(8)
            .child(Widget::button("Reset").name("reset")),
    );
    // Both before the next frame: the order of the calls counts, not the order in the tree.
    s.ui.set_visible(settings, true);
    s.ui.set_visible(confirm, true);
    assert!(s.text().contains("Confirm"));
    assert_eq!(s.ui.focus(), Some(named(&s, "yes")));
    s.key(Key::Esc);
    s.draw();
    assert!(!s.ui.is_visible(confirm));
    assert_eq!(s.ui.focus(), Some(named(&s, "reset")));
}

#[test]
fn each_dialog_gives_the_focus_back_to_what_opened_it() {
    let mut s = Screen::new(40, 12);
    let root = s.ui.root();
    s.ui.add(root, Widget::button("main").name("main"));
    s.ui.add(root, Widget::button("other").name("other"));
    let a = s.ui.add(
        root,
        Widget::dialog("A").visible(false).children([
            Widget::button("first").name("first"),
            Widget::button("open B").name("open"),
        ]),
    );
    let b = s.ui.add(
        root,
        Widget::dialog("B")
            .visible(false)
            .child(Widget::button("in B")),
    );
    s.draw();
    s.key(Key::Tab);
    let other = named(&s, "other");
    assert_eq!(s.ui.focus(), Some(other));
    s.ui.set_visible(a, true);
    s.draw();
    s.key(Key::Tab);
    s.ui.set_visible(b, true);
    s.draw();
    s.key(Key::Esc);
    s.draw();
    assert_eq!(s.ui.focus(), Some(named(&s, "open")));
    s.key(Key::Esc);
    s.draw();
    assert_eq!(s.ui.focus(), Some(other));

    // Both closed at once, and the one below closed first.
    for close_below_first in [false, true] {
        s.ui.set_visible(a, true);
        s.draw();
        s.key(Key::Tab);
        s.ui.set_visible(b, true);
        s.draw();
        s.ui.set_visible(a, false);
        if close_below_first {
            s.draw();
        }
        s.ui.set_visible(b, false);
        s.draw();
        assert_eq!(s.ui.focus(), Some(other));
    }
}

#[test]
fn removing_a_tab_before_the_shown_one_keeps_the_page() {
    let mut s = Screen::new(30, 4);
    let root = s.ui.root();
    let tabs = s.ui.add(
        root,
        Widget::tabs()
            .tab("A", Widget::label("page A"))
            .tab("B", Widget::label("page B"))
            .tab("C", Widget::label("page C")),
    );
    s.ui.set_selected(tabs, Some(1));
    let first = s.ui.children(tabs)[0];
    s.ui.remove(first);
    assert!(s.text().contains("page B"));
    assert_eq!(s.ui.selected(tabs), Some(0));
}

#[test]
fn a_dialog_taller_than_the_screen_scrolls_to_its_buttons() {
    // A very long question, as in the notes example.
    let mut s = Screen::new(40, 10);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::dialog("Delete").children([
            Widget::label(format!("first {}", "very long title ".repeat(60))),
            Widget::hbox().children([
                Widget::button("Keep it").name("keep"),
                Widget::button("Delete it").name("delete"),
            ]),
        ]),
    );
    assert!(s.text().contains("[ Keep it ]"));
    assert_eq!(s.ui.focus(), Some(named(&s, "keep")));
    s.key(Key::Tab);
    s.draw();
    s.key(Key::Enter);
    assert_eq!(s.events(), [UiEvent::Click(named(&s, "delete"))]);
    // The arrows and the wheel reach the start of the question, and come back.
    for _ in 0..40 {
        s.key(Key::Up);
    }
    assert!(s.text().contains("first"), "{}", s.text());
    for _ in 0..20 {
        s.mouse(20, 5, MouseKind::WheelDown);
    }
    s.click_on(named(&s, "keep"));
    assert_eq!(s.events(), [UiEvent::Click(named(&s, "keep"))]);
}

#[test]
fn tab_reaches_every_control_of_a_long_dialog() {
    for border in [Border::Single, Border::None] {
        let mut s = Screen::new(40, 8);
        let root = s.ui.root();
        let options = (0..10).map(|n| Widget::checkbox(format!("option {n}"), false));
        s.ui.add(
            root,
            Widget::dialog("Options")
                .width(30)
                .border(border)
                .children(options)
                .child(Widget::button("OK").name("ok")),
        );
        assert!(s.text().contains("option 0"));
        for _ in 0..10 {
            s.key(Key::Tab);
        }
        let ok = named(&s, "ok");
        assert_eq!(s.ui.focus(), Some(ok));
        let text = s.text();
        assert!(
            text.contains("[ OK ]") && text.contains("Options"),
            "{text}"
        );
        s.key(Key::Enter);
        assert_eq!(s.events(), [UiEvent::Click(ok)]);
    }
}

#[test]
fn a_long_dialog_with_nothing_to_choose_is_read_with_the_arrows() {
    let mut s = Screen::new(30, 8);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::dialog("About").child(Widget::label(format!("{}last", "line\n".repeat(20)))),
    );
    assert!(!s.text().contains("last"));
    for _ in 0..30 {
        s.key(Key::Down);
    }
    assert!(s.text().contains("last"), "{}", s.text());
}

#[test]
fn a_scroll_view_shows_the_selected_row_and_the_cursor() {
    let mut s = Screen::new(20, 5);
    let root = s.ui.root();
    let view = s.ui.add(root, Widget::scroll_view().height(4));
    let list =
        s.ui.add(view, Widget::list((0..30).map(|n| format!("item {n}"))));
    s.draw();
    for _ in 0..12 {
        s.key(Key::Down);
        s.draw();
    }
    assert_eq!(s.ui.selected(list), Some(12));
    assert!(s.text().contains("item 12"), "{}", s.text());
    for _ in 0..12 {
        s.key(Key::Up);
    }
    assert!(s.text().contains("item 0"), "{}", s.text());

    let mut s = Screen::new(20, 5);
    let root = s.ui.root();
    let view = s.ui.add(root, Widget::scroll_view().height(4));
    s.ui.add(view, Widget::text_area("").height(10));
    s.draw();
    for letter in "abcdefg".chars() {
        s.typed(&letter.to_string());
        s.draw();
        assert!(s.text().contains(letter), "{}", s.text());
        s.key(Key::Enter);
    }
    // The cursor line and what was typed last.
    assert!(s.text().contains('g'), "{}", s.text());
}

#[test]
fn a_game_gets_the_keyboard_back_from_a_button_on_screen() {
    let mut s = Screen::new(20, 5);
    s.ui.set_auto_focus(false);
    let root = s.ui.root();
    let mute = s.ui.add(root, Widget::button("Mute").width(10));
    for give_back in [0, 1] {
        s.click_on(mute);
        assert_eq!(s.ui.focus(), Some(mute));
        s.events();
        if give_back == 0 {
            assert!(!s.click(15, 3), "the empty cell is the game's");
        } else {
            assert!(s.key(Key::Esc));
        }
        assert_eq!(s.ui.focus(), None);
        assert!(!s.key(Key::Char(' ')));
        assert!(!s.key(Key::Enter));
        assert!(!s.key(Key::Esc));
        assert_eq!(s.events(), []);
    }
}

#[test]
fn releases_go_where_the_press_went() {
    let left = MouseButton::Left;
    let mut s = Screen::new(20, 5);
    s.ui.set_auto_focus(false);
    let root = s.ui.root();
    let button = s.ui.add(root, Widget::button("Mute").width(10));
    s.draw();
    // A drag from the game that ends on the button.
    assert!(!s.mouse(5, 3, MouseKind::Down(left)));
    assert!(!s.mouse(3, 0, MouseKind::Moved));
    assert!(!s.mouse(3, 0, MouseKind::Up(left)));
    assert!(!s.mouse(3, 0, MouseKind::Up(MouseButton::Right)));
    // And one from the button that ends on the game.
    assert!(s.mouse(3, 0, MouseKind::Down(left)));
    assert!(s.mouse(5, 3, MouseKind::Moved));
    assert!(s.mouse(5, 3, MouseKind::Up(left)));
    assert_eq!(s.events(), []);

    let release = |s: &mut Screen, key| s.event(Event::Key(KeyEvent::release(key)));
    s.ui.set_focus(None);
    // Held by the game when a dialog opens: the game must see it released.
    assert!(!s.key(Key::Right));
    let dialog =
        s.ui.add(root, Widget::dialog("Pause").child(Widget::button("Go")));
    s.draw();
    assert!(!release(&mut s, Key::Right));
    // Pressed on the dialog: the release is the interface's, even after it closes.
    assert!(s.key(Key::Esc));
    s.draw();
    assert!(!s.ui.is_visible(dialog));
    assert!(release(&mut s, Key::Esc));
    assert!(s.ui.exists(button));
}

#[test]
fn huge_percent_sizes_neither_panic_nor_stall() {
    for percent in [1e9, 1e30, f32::MAX] {
        let huge = Size::Percent(percent);
        let mut s = Screen::new(200, 50);
        let root = s.ui.root();
        let row = s.ui.add(root, Widget::hbox().child(Widget::button("b")));
        // Nested, the shares multiply.
        let mut inner = row;
        for _ in 0..20 {
            let panel = Widget::panel("p")
                .width(huge)
                .height(huge)
                .min_width(huge)
                .min_height(huge);
            inner = s.ui.add(inner, panel);
        }
        for widget in [
            Widget::slider(0.0, 1.0, 0.5),
            Widget::progress_bar(0.5),
            Widget::list(["item"]).height(huge),
            Widget::scroll_view().height(huge),
        ] {
            s.ui.add(inner, widget.width(huge).min_width(huge));
        }
        let start = std::time::Instant::now();
        s.draw();
        s.click(100, 25);
        s.key(Key::Tab);
        s.draw();
        let taken = start.elapsed();
        assert!(taken.as_secs_f64() < 2.0, "{percent}: {taken:?}");
    }
}

#[test]
fn a_long_label_beside_buttons_does_not_take_the_screen() {
    for cols in [12, 24, 40] {
        let mut s = Screen::new(cols, 8);
        let root = s.ui.root();
        s.ui.add(root, Widget::label("top"));
        let row = s.ui.add(root, Widget::hbox().gap(1));
        let save = s.ui.add(row, Widget::button("Save"));
        s.ui.add(row, Widget::button("Quit"));
        let status = Widget::label("Folder: /a/very/long/path/that/goes/on/and/on").grow(1.0);
        s.ui.add(row, status);
        s.draw();
        assert!(s.ui.rect(save).h <= 8, "{cols}: {:?}", s.ui.rect(save));
        assert!(s.text().contains("[ Save ]"), "{cols}:\n{}", s.text());
    }
}

#[test]
fn the_selected_tab_is_always_in_the_row_of_titles() {
    let mut s = Screen::new(30, 3);
    let root = s.ui.root();
    let mut widget = Widget::tabs();
    for n in 0..8 {
        widget = widget.tab(format!("Section {n}"), Widget::label(format!("page {n}")));
    }
    let tabs = s.ui.add(root, widget);
    s.draw();
    assert!(s.row(0).ends_with('›'), "{}", s.row(0));
    for n in 1..8 {
        s.key(Key::Right);
        let title = s.row(0);
        assert!(title.contains(&format!("Section {n}")), "{n}: {title}");
        assert_eq!(title.starts_with('‹'), n >= 2, "{title}");
    }
    assert!(!s.row(0).contains('›'));
    // The mark on the left leads back.
    s.click(0, 0);
    assert_eq!(s.ui.selected(tabs), Some(6));
    for _ in 0..5 {
        s.click(0, 0);
        s.draw();
    }
    // With the first one on screen there is no mark on that side.
    assert_eq!(s.ui.selected(tabs), Some(1));
    assert!(s.row(0).starts_with("  Section 0"), "{}", s.row(0));
    s.click(29, 0);
    assert_eq!(s.ui.selected(tabs), Some(2));
}

#[test]
fn the_knob_of_a_slider_with_the_keyboard_stands_out() {
    for theme in [Theme::dark(), Theme::light()] {
        let mut s = Screen::new(30, 3);
        s.ui.set_theme(theme);
        let root = s.ui.root();
        s.ui.add(root, Widget::slider(0.0, 10.0, 5.0));
        let grid = s.draw();
        // The cell of the knob is lit with the color of the focus, not left dark on the panel.
        let lit: Vec<_> = (0..30)
            .filter_map(|x| grid.get(x, 0))
            .filter(|cell| cell.style.bg == theme.focus.bg)
            .collect();
        assert_eq!(lit.len(), 1, "{}", s.text());
        assert_eq!(lit[0].ch, '┃');
        assert_ne!(lit[0].style.bg, theme.panel.bg);
    }
}

#[test]
fn the_mono_theme_tells_disabled_controls_and_the_slider_knob_apart() {
    let mut s = Screen::new(30, 6);
    s.ui.set_theme(Theme::mono());
    let root = s.ui.root();
    s.ui.add(root, Widget::slider(0.0, 10.0, 5.0));
    s.ui.add(root, Widget::checkbox("off", true).enabled(false));
    s.ui.add(root, Widget::button("No").enabled(false));
    let text = s.text();
    assert!(
        text.contains("(x) off") && text.contains("( No )"),
        "{text}"
    );
    // The focused knob is still a block: it is the number that is inverted.
    let grid = s.draw();
    let knob = (0..30).find(|&x| grid.get(x, 0).is_some_and(|c| c.ch == '█'));
    let knob = grid.get(knob.expect("a knob"), 0).unwrap();
    assert!(!knob.style.attrs.contains(Attrs::REVERSE));
    assert!(
        grid.get(29, 0)
            .unwrap()
            .style
            .attrs
            .contains(Attrs::REVERSE)
    );
}

/// A list of `n` numbered lines.
fn long_list(n: usize) -> Widget {
    Widget::list((0..n).map(|i| format!("item {i}")))
}

#[test]
fn what_scrolls_inside_a_box_leaves_the_rest_on_screen() {
    let boxed: [(&str, Widget); 8] = [
        ("panel", Widget::panel("P").child(long_list(100))),
        (
            "growing list",
            Widget::panel("P").child(long_list(100).grow(1.0)),
        ),
        ("vbox", Widget::vbox().child(long_list(100))),
        (
            "table",
            Widget::hbox().child(Widget::panel("T").child(Widget::table(
                ["n"],
                (0..100).map(|i| vec![format!("item {i}")]).collect(),
            ))),
        ),
        (
            "list with a height",
            Widget::panel("P").child(long_list(100).height(20)),
        ),
        (
            "scroll view",
            Widget::panel("P").child(
                Widget::scroll_view()
                    .grow(1.0)
                    .children((0..50).map(|i| Widget::label(format!("item {i}")))),
            ),
        ),
        (
            "tabs",
            Widget::panel("P").child(Widget::tabs().tab("one", long_list(100))),
        ),
        (
            "grid",
            Widget::panel("P").child(Widget::grid(2).children([long_list(100), long_list(100)])),
        ),
    ];
    for (name, widget) in boxed {
        let mut s = Screen::new(30, 10);
        let root = s.ui.root();
        let added = s.ui.add(root, widget);
        let ok = s.ui.add(root, Widget::button("OK"));
        s.draw();
        let (area, button) = (s.ui.rect(added), s.ui.rect(ok));
        assert_eq!(button.y, 9, "{name}: {area:?}\n{}", s.text());
        assert_eq!(area.h, 9, "{name}");
        // The wheel over what is inside moves it.
        let before = s.text();
        s.mouse(3, 5, MouseKind::WheelDown);
        assert_ne!(s.text(), before, "{name}");
    }
}

#[test]
fn a_box_of_what_scrolls_in_a_long_dialog_keeps_a_row() {
    let mut s = Screen::new(30, 10);
    let root = s.ui.root();
    let list = long_list(100).name("list");
    s.ui.add(
        root,
        Widget::dialog("D")
            .children((0..20).map(|i| Widget::label(format!("text {i}"))))
            .child(Widget::panel("P").child(list)),
    );
    s.draw();
    assert!(s.ui.rect(named(&s, "list")).h >= 1);
}

#[test]
fn a_long_menu_scrolls_to_the_selected_entry() {
    let entries = || (0..30).map(|i| format!("command {i}"));
    for (name, above, widget) in [
        ("alone", 0, Widget::menu(entries())),
        ("under a button", 1, Widget::menu(entries())),
        (
            "in a row",
            1,
            Widget::hbox().child(Widget::menu(entries()).name("menu")),
        ),
        (
            "in a panel",
            0,
            Widget::panel("P").child(Widget::menu(entries())),
        ),
    ] {
        let mut s = Screen::new(30, 9);
        let root = s.ui.root();
        if above > 0 {
            s.ui.add(root, Widget::button("top"));
        }
        let added = s.ui.add(root, widget);
        let menu = s.ui.find("menu").unwrap_or_else(|| {
            let inner = s.ui.children(added);
            inner.first().copied().unwrap_or(added)
        });
        s.ui.add(root, Widget::label("below"));
        s.draw();
        s.ui.set_focus(Some(menu));
        for _ in 0..20 {
            s.key(Key::Down);
        }
        assert_eq!(s.ui.selected(menu), Some(20));
        let screen = s.text();
        assert!(screen.contains("command 20"), "{name}\n{screen}");
        assert!(screen.contains("below"), "{name}\n{screen}");
        for _ in 0..9 {
            s.key(Key::Down);
        }
        let screen = s.text();
        assert!(screen.contains("command 29"), "{name}\n{screen}");
    }
}

#[test]
fn no_widget_paints_outside_its_box() {
    let beside = |widget: Widget| {
        let mut s = Screen::new(30, 2);
        let root = s.ui.root();
        let row = s.ui.add(root, Widget::hbox());
        s.ui.add(row, Widget::label("Name:").width(5));
        let id = s.ui.add(row, widget);
        s.ui.add(row, Widget::label("|END"));
        (s, id)
    };
    // Wide letters half scrolled out on the left of a field.
    let (mut s, _) = beside(Widget::text_input("").width(10));
    s.draw();
    s.typed("漢字漢字漢字漢字");
    let row = s.row(0);
    assert!(row.starts_with("Name:"), "{row}");
    assert!(row.contains("|END"), "{row}");
    for widget in [
        Widget::text_input("").placeholder("Search your notes here"),
        Widget::web_view("https://example.org/a/long/address"),
        Widget::button("A long button"),
        Widget::checkbox("A long check box", true),
        Widget::slider(0.0, 1000.0, 500.0),
    ] {
        for width in [1, 3, 8] {
            let (mut s, id) = beside(widget.clone().width(width));
            let text = s.text();
            let rect = s.ui.rect(id);
            assert_eq!((rect.x, rect.w), (5, i32::from(width)), "{text}");
            let row: Vec<char> = s.row(0).chars().collect();
            let after = rect.right() as usize;
            let rest: String = row[after..].iter().collect();
            assert_eq!(rest.trim_end(), "|END", "{width}: {text}");
            // The row below: nothing left or right of the box.
            let below: Vec<char> = s.row(1).chars().collect();
            let outside = below
                .iter()
                .enumerate()
                .filter(|&(x, _)| (x as i32) < rect.x || x as i32 >= rect.right());
            assert!(outside.into_iter().all(|(_, &c)| c == ' '), "{text}");
        }
    }
}

#[test]
fn setting_the_same_again_keeps_what_the_wheel_scrolled_to() {
    let mut s = Screen::new(30, 4);
    let root = s.ui.root();
    let items = || (0..30).map(|i| format!("item {i}"));
    let list = s.ui.add(root, long_list(30).height(4));
    s.draw();
    s.mouse(3, 1, MouseKind::WheelDown);
    let scrolled = s.text();
    assert!(!scrolled.contains("item 0"), "{scrolled}");
    s.ui.set_items(list, items());
    s.ui.set_selected(list, Some(0));
    assert_eq!(s.text(), scrolled);
    // Another selection is shown, also the one left when the list gets shorter.
    s.ui.set_selected(list, Some(1));
    assert!(s.row(0).contains("item 1"), "{}", s.text());
    s.ui.set_selected(list, Some(29));
    s.draw();
    s.ui.set_items(list, items().take(10));
    assert!(s.text().contains("item 9"), "{}", s.text());
}

#[test]
fn a_smaller_screen_keeps_the_selected_row_and_the_cursor_in_view() {
    let mut s = Screen::new(30, 20);
    let root = s.ui.root();
    let list = s.ui.add(root, long_list(30).grow(1.0));
    let lines: Vec<String> = (0..30).map(|i| format!("line {i}")).collect();
    let area =
        s.ui.add(root, Widget::text_area(&lines.join("\n")).grow(1.0));
    s.draw();
    s.ui.set_selected(list, Some(8));
    s.ui.set_focus(Some(area));
    s.draw();
    for _ in 0..8 {
        s.key(Key::Down);
    }
    s.draw();
    s.ui.layout(30, 6);
    s.grid = CellGrid::new(30, 6);
    let screen = s.text();
    assert!(screen.contains("item 8"), "{screen}");
    assert!(screen.contains("line 8"), "{screen}");
}

#[test]
fn the_wheel_over_a_slider_scrolls_the_page_it_is_on() {
    let mut s = Screen::new(30, 4);
    let root = s.ui.root();
    let slider = s.ui.add(root, Widget::slider(0.0, 100.0, 50.0));
    s.draw();
    // With nothing to scroll, the wheel moves the slider.
    s.mouse(2, 0, MouseKind::WheelDown);
    assert_ne!(s.ui.number(slider), Some(50.0));

    s.ui.remove(slider);
    let view = s.ui.add(root, Widget::scroll_view().height(4));
    let slider = s.ui.add(view, Widget::slider(0.0, 100.0, 50.0));
    for i in 0..10 {
        s.ui.add(view, Widget::label(format!("line {i}")));
    }
    s.draw();
    // Down to the end and further, and back.
    for kind in [MouseKind::WheelDown; 8] {
        s.mouse(2, 0, kind);
        s.draw();
    }
    assert!(s.text().contains("line 9"), "{}", s.text());
    for _ in 0..8 {
        s.mouse(2, 0, MouseKind::WheelUp);
        s.draw();
    }
    assert_eq!(s.ui.number(slider), Some(50.0));
    assert!(
        s.ui.take_events()
            .iter()
            .all(|e| *e != UiEvent::Change(slider))
    );
}

#[test]
fn what_does_not_fit_is_cut_at_the_end_not_the_start() {
    let mut s = Screen::new(20, 6);
    let root = s.ui.root();
    s.ui.add(
        root,
        Widget::dialog("Paused").child(Widget::hbox().gap(1).justify(Align::Center).children([
            Widget::button("Resume").name("resume"),
            Widget::button("Quit game"),
        ])),
    );
    assert!(s.text().contains("[ Resume ]"), "{}", s.text());
    let mut s = Screen::new(8, 4);
    let root = s.ui.root();
    let column = s.ui.add(root, Widget::vbox().align(Align::Center));
    s.ui.add(column, Widget::label("a long line of text").wrap(false));
    assert!(s.row(0).starts_with("a long"), "{}", s.text());
}

#[test]
fn the_root_and_dialogs_stay_within_a_tiny_screen() {
    let mut s = Screen::new(20, 3);
    let root = s.ui.root();
    let boxes = || (0..6).map(|_| Widget::panel("P").child(long_list(10)));
    s.ui.add(root, Widget::vbox().grow(1.0).children(boxes()));
    let ok = s.ui.add(root, Widget::button("OK"));
    let dialog =
        s.ui.add(root, Widget::dialog("D").visible(false).children(boxes()));
    s.draw();
    assert_eq!(s.ui.rect(s.ui.root()).h, 3);
    assert_eq!(s.ui.rect(ok).y, 2, "{}", s.text());
    s.ui.set_visible(dialog, true);
    s.draw();
    assert!(s.ui.rect(dialog).h <= 3, "{:?}", s.ui.rect(dialog));
}

#[test]
fn a_menu_without_a_border_takes_clicks_on_the_entry_under_the_pointer() {
    let mut s = Screen::new(30, 8);
    let root = s.ui.root();
    let menu = Widget::menu(["one", "two", "three"]).border(Border::None);
    let menu = s.ui.add(root, menu);
    s.draw();
    for (row, entry) in ["one", "two", "three"].iter().enumerate() {
        assert!(s.row(row).contains(entry), "{}", s.text());
        s.click(2, row as i32);
        assert_eq!(s.ui.take_events(), [UiEvent::Activate(menu, row)]);
    }
    // And it scrolls to its last entry.
    s.ui.set_menu_items(menu, (0..20).map(|i| format!("entry {i}")));
    s.draw();
    for _ in 0..10 {
        s.mouse(2, 3, MouseKind::WheelDown);
    }
    assert!(s.row(7).contains("entry 19"), "{}", s.text());
}
