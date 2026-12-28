//! The icon in the menu bar of macOS or in the tray of a Linux desktop, with a menu of the system, and a window with
//! the same content for desktops without a tray.
use super::service::{command, picture, rows, summary, used, Command, Mood, Row};
use super::theme::{self, Kind};
use super::*;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The size of the picture; the system scales it to its bar.
const SIZE: usize = 64;

pub struct Tray {
    icon: Option<TrayIcon>,
    /// The commands of the menu; their numbers are the names of the items.
    commands: Vec<Command>,
    /// What the menu says now, so as not to build it again without a need.
    said: Vec<String>,
}

impl Tray {
    pub fn new() -> Tray {
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| {
            if let Some(c) = e.id.0.parse().ok().and_then(|i: usize| COMMANDS.lock().unwrap().get(i).copied()) {
                command(c);
            }
        })));
        TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
            // On macOS a click opens the menu by itself; on Linux only the right button does.
            if cfg!(target_os = "linux") && matches!(e, TrayIconEvent::Click { button: tray_icon::MouseButton::Left, button_state: tray_icon::MouseButtonState::Up, .. }) {
                show(Panel::default);
            }
        }));
        let mut t = Tray { icon: None, commands: vec![], said: vec![] };
        t.refresh();
        t
    }

    pub fn refresh(&mut self) {
        let (dot, tip) = summary();
        let icon = Icon::from_rgba(picture(SIZE, dot), SIZE as u32, SIZE as u32).ok();
        let rows = rows();
        let said: Vec<String> = rows.iter().map(words).collect();
        let menu = (said != self.said || self.icon.is_none()).then(|| self.menu(&rows));
        self.said = said;
        match &self.icon {
            Some(i) => {
                let _ = i.set_icon(icon);
                let _ = i.set_tooltip(Some(tip));
                if let Some(m) = menu {
                    i.set_menu(Some(Box::new(m)));
                }
            }
            None => {
                let mut b = TrayIconBuilder::new().with_id("broccolino").with_title(if cfg!(target_os = "macos") { "" } else { "Broccolino" }).with_tooltip(tip).with_menu_on_left_click(cfg!(target_os = "macos"));
                if let Some(i) = icon {
                    b = b.with_icon(i);
                }
                if let Some(m) = menu {
                    b = b.with_menu(Box::new(m));
                }
                // Without a tray the program works as before, and starting it again shows the window.
                self.icon = b.build().map_err(|e| eprintln!("{e}")).ok();
            }
        }
    }

    fn menu(&mut self, rows: &[Row]) -> Menu {
        self.commands.clear();
        let m = Menu::new();
        for r in rows {
            let text = words(r).replace('&', "&&"); // a single one would mark a letter
            let _ = match r {
                Row::Line => m.append(&PredefinedMenuItem::separator()),
                Row::Item(c, _) => {
                    self.commands.push(*c);
                    m.append(&MenuItem::with_id((self.commands.len() - 1).to_string(), text, true, None))
                }
                _ => text.split('\n').try_for_each(|l| m.append(&MenuItem::new(l, false, None))),
            };
        }
        COMMANDS.lock().unwrap().clone_from(&self.commands);
        m
    }
}

static COMMANDS: std::sync::Mutex<Vec<Command>> = std::sync::Mutex::new(Vec::new());

fn words(r: &Row) -> String {
    match r {
        Row::Account(a) => format!("{} ({})\n{}", a.name, a.email, used(a)),
        Row::Status(mood, t) => format!("{} {t}", ["●", "◌", "▲"][*mood as usize]),
        Row::Item(_, t) => t.clone(),
        Row::Line => String::new(),
    }
}

/// The menu as a window.
#[derive(Default)]
pub struct Panel;

impl View for Panel {
    fn title(&self) -> String {
        "Broccolino".into()
    }

    fn size(&self) -> Size {
        Size { width: 380.0, height: None }
    }

    fn name(&self) -> String {
        "panel".into()
    }

    fn ui(&mut self, ui: &mut Ui) {
        draw(ui, rows());
        close_on_esc(ui);
    }
}

/// Draws the rows like the account menu in the web panel.
fn draw(ui: &mut Ui, rows: Vec<Row>) {
    for r in rows {
        match r {
            Row::Account(a) => {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(64.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 8.0, theme::CARD);
                    theme::picture(ui, &crate::broccoli::avatar(&a.avatar), r.shrink(8.0));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        theme::title(ui, &a.name);
                        theme::small(ui, &a.email);
                        ui.label(egui::RichText::new(used(&a)).font(theme::font(theme::SMALL)));
                    });
                });
                if let Some(l) = a.limit {
                    let part = if l == 0 { 1.0 } else { (a.used as f32 / l as f32).min(1.0) };
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
                    ui.painter().rect_filled(r, 3.0, theme::LINE);
                    ui.painter().rect_filled(r.with_max_x(r.min.x + r.width() * part), 3.0, if part >= 0.95 { theme::RED } else { theme::LEAF });
                }
            }
            Row::Status(mood, t) => drop(ui.horizontal_top(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 16.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, [theme::LEAF, theme::AMBER, theme::RED][mood as usize]);
                let color = if mood == Mood::Bad { theme::RED } else { theme::SOFT };
                ui.add(egui::Label::new(egui::RichText::new(t).font(theme::font(theme::SMALL)).color(color)).wrap());
            })),
            Row::Item(c, t) => {
                if theme::button_sized(ui, &t, Kind::Plain, true, egui::vec2(ui.available_width(), theme::CONTROL)).clicked() {
                    command(c);
                }
            }
            Row::Line => ui.add_space(2.0),
        }
    }
}
