//! The windows of the desktop program and its icon in the notification area. The same code draws the windows on
//! Windows, Linux and macOS, so they look alike everywhere.
mod look;
mod model;
mod notice;
mod pages;
mod raster;
pub mod service;
mod setup;
mod share;
mod sysfont;
pub mod theme;
#[cfg(not(windows))]
#[path = "tray_unix.rs"]
pub mod tray;
#[cfg(windows)]
#[path = "tray_windows.rs"]
pub mod tray;
#[cfg(windows)]
mod traymenu;
pub mod update;
mod versions;

pub use notice::Notice;
pub use pages::{Page, What};
pub use setup::Setup;
pub use share::Share;
pub use update::Update;
pub use versions::Versions;

use anyhow::{Context as _, Result};
use egui::{Context, Ui, ViewportCommand};
use egui_winit::winit;
use std::num::NonZeroU32;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle};
use winit::window::{Window, WindowId};

pub struct Size {
    pub width: f32,
    /// `None`: as high as the content.
    pub height: Option<f32>,
}

/// The content of one window.
pub trait View {
    fn title(&self) -> String;
    fn size(&self) -> Size;
    fn ui(&mut self, ui: &mut Ui);
    /// The user came back to this window from another one.
    fn front(&mut self, _: &Context) {}
    /// A second window with the same name is not opened; the first one comes to the front.
    fn name(&self) -> String {
        String::new()
    }
    /// It is in the middle of something, so opening it again must not start it anew.
    fn stays(&self) -> bool {
        false
    }
}

const MARGIN: i8 = 24;

/// Draws a view with what is common to all of them. Gives the height the content needs.
fn frame(view: &mut dyn View, ui: &mut Ui) -> f32 {
    let fits = view.size().height.is_none();
    let panel = egui::Frame::new().fill(theme::bg()).inner_margin(if fits { egui::Margin::ZERO } else { MARGIN.into() });
    let used = egui::CentralPanel::default().frame(panel).show(ui, |ui| {
        if !fits {
            view.ui(ui);
            return 0.0;
        }
        // On a small screen the content may not fit.
        let inside = egui::Frame::new().inner_margin(MARGIN);
        let area = egui::ScrollArea::vertical().auto_shrink([false, true]).content_margin(egui::Margin::ZERO);
        area.show(ui, |ui| inside.show(ui, |ui| view.ui(ui)).response.rect.height()).inner
    });
    used.inner
}

/// Closes the window with Esc. Called by the views, because a question over the window is closed first.
fn close_on_esc(ui: &Ui) {
    if !egui::Popup::is_any_open(ui.ctx()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        close(ui);
    }
}

fn close(ui: &Ui) {
    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
}

type Job<V> = Box<dyn FnOnce(&mut V) + Send>;

/// Work done beside the window, so that nothing freezes while the server is slow.
struct Jobs<V> {
    send: Sender<Job<V>>,
    done: Receiver<Job<V>>,
    waiting: usize,
}

impl<V: 'static> Jobs<V> {
    fn new() -> Self {
        let (send, done) = channel();
        Jobs { send, done, waiting: 0 }
    }

    /// Does `work` in the background and passes its result to `then`.
    fn start<T: Send + 'static>(&mut self, ctx: &Context, work: impl FnOnce() -> Result<T> + Send + 'static, then: impl FnOnce(&mut V, &Context, Result<T>) + Send + 'static) {
        self.waiting += 1;
        let (send, ctx) = (self.send.clone(), ctx.clone());
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| Err(anyhow::anyhow!("internal error")));
            let ctx2 = ctx.clone();
            let _ = send.send(Box::new(move |v| then(v, &ctx2, r))); // fails when the window has been closed
            ctx.request_repaint();
        });
    }

    fn next(&mut self) -> Option<Job<V>> {
        let j = self.done.try_recv().ok()?;
        self.waiting -= 1;
        Some(j)
    }
}

type Make = Box<dyn FnOnce() -> Box<dyn View> + Send>;

pub(crate) enum Event {
    Show(Make),
    Repaint(u64, Duration),
    Access(egui_winit::accesskit_winit::Event),
    /// The state of the synchronization has changed.
    Tray,
    /// The colours or the icon have changed.
    Look,
    #[cfg_attr(windows, allow(dead_code))]
    Order(crate::client::autostart::Order),
    Quit,
}

impl From<egui_winit::accesskit_winit::Event> for Event {
    fn from(e: egui_winit::accesskit_winit::Event) -> Self {
        Event::Access(e)
    }
}

static LOOP: OnceLock<EventLoopProxy<Event>> = OnceLock::new();

pub(crate) fn send(e: Event) {
    if let Some(l) = LOOP.get() {
        let _ = l.send_event(e); // fails only at the very end of the program
    }
}

/// Opens a window. Can be called from any thread.
pub fn show<V: View + 'static>(make: impl FnOnce() -> V + Send + 'static) {
    send(Event::Show(Box::new(|| Box::new(make()))));
}

/// Shows the windows given by [`show`] in `start` until the program is told to quit; without `tray` until the last one
/// is closed.
pub fn run(tray: bool, start: impl FnOnce()) -> Result<()> {
    let mut b = EventLoop::with_user_event();
    #[cfg(target_os = "macos")]
    winit::platform::macos::EventLoopBuilderExtMacOS::with_activation_policy(&mut b, winit::platform::macos::ActivationPolicy::Accessory);
    let l = b.build().context("the windows cannot be shown")?;
    let _ = LOOP.set(l.create_proxy());
    start();
    let mut app = App { tray, icon: None, display: None, windows: Vec::new(), last: 0 };
    l.run_app(&mut app).context("the windows cannot be shown")
}

struct App {
    tray: bool,
    icon: Option<tray::Tray>,
    display: Option<softbuffer::Context<OwnedDisplayHandle>>,
    windows: Vec<Shown>,
    last: u64,
}

struct Shown {
    /// The number by which a view asks to be drawn again.
    id: u64,
    view: Box<dyn View>,
    title: String,
    ctx: Context,
    state: egui_winit::State,
    surface: softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>,
    window: Arc<Window>,
    textures: raster::Textures,
    height: f32,
    due: Option<Instant>,
}

impl App {
    fn open(&mut self, l: &ActiveEventLoop, view: Box<dyn View>) -> Result<()> {
        let name = view.name();
        if let Some(w) = self.windows.iter_mut().find(|w| !name.is_empty() && w.view.name() == name) {
            if !w.view.stays() {
                w.view = view;
            }
            w.window.set_minimized(false);
            w.window.focus_window();
            w.window.request_redraw();
            return Ok(());
        }
        let (size, title) = (view.size(), view.title());
        let monitor = under_cursor(l).or_else(|| l.primary_monitor()).or_else(|| l.available_monitors().next());
        let inner = LogicalSize::new(size.width, size.height.unwrap_or(400.0));
        let mut a = Window::default_attributes().with_title(&title).with_inner_size(inner).with_visible(false).with_resizable(size.height.is_some()).with_theme(Some(winit::window::Theme::Dark));
        if size.height.is_some() {
            a = a.with_min_inner_size(LogicalSize::new(size.width, 400.0));
        }
        a = dress(a);
        let window = Arc::new(l.create_window(a)?);
        if self.display.is_none() {
            self.display = Some(softbuffer::Context::new(l.owned_display_handle()).map_err(|e| anyhow::anyhow!("{e}"))?);
        }
        let surface = softbuffer::Surface::new(self.display.as_ref().context("no display")?, window.clone()).map_err(|e| anyhow::anyhow!("{e}"))?;
        let ctx = Context::default();
        theme::apply(&ctx);
        self.last += 1;
        let id = self.last;
        ctx.set_request_repaint_callback(move |i| send(Event::Repaint(id, i.delay)));
        let mut state = egui_winit::State::new(ctx.clone(), egui::ViewportId::ROOT, &window, Some(window.scale_factor() as f32), None, Some(8192));
        if let Some(p) = LOOP.get() {
            state.init_accesskit(l, &window, p.clone());
        }
        let mut w = Shown { id, view, title, ctx, state, surface, window, textures: Default::default(), height: size.height.unwrap_or(0.0), due: None };
        // The first drawing tells how high the window has to be, so it happens before the window can be seen.
        w.draw();
        if let Some(m) = monitor {
            let (own, all, from) = (w.window.outer_size(), m.size(), m.position());
            let fixed = (w.height as f64 * w.window.scale_factor()) as u32;
            let high = if size.height.is_some() { own.height } else { fixed + 40 };
            // A little above the middle, with room to grow.
            w.window.set_outer_position(PhysicalPosition::new(from.x + all.width.saturating_sub(own.width) as i32 / 2, from.y + all.height.saturating_sub(high) as i32 / 3));
        }
        w.window.set_visible(true);
        w.window.focus_window();
        w.window.request_redraw();
        self.windows.push(w);
        Ok(())
    }

    fn close(&mut self, l: &ActiveEventLoop, i: usize) {
        self.windows.remove(i);
        if self.windows.is_empty() && !self.tray {
            l.exit();
        }
    }
}

/// The screen on which the user is working.
#[cfg(windows)]
fn under_cursor(l: &ActiveEventLoop) -> Option<winit::monitor::MonitorHandle> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    l.available_monitors().find(|m| {
        let (at, size) = (m.position(), m.size());
        (at.x..at.x + size.width as i32).contains(&p.x) && (at.y..at.y + size.height as i32).contains(&p.y)
    })
}

#[cfg(not(windows))]
fn under_cursor(_: &ActiveEventLoop) -> Option<winit::monitor::MonitorHandle> {
    None
}

/// The icon, and the name by which a Linux desktop connects the window with the program.
fn dress(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    #[cfg(windows)]
    let a = {
        let own = look::has_icon().then(|| winit::window::Icon::from_rgba(service::picture(64, None), 64, 64).ok());
        winit::platform::windows::WindowAttributesExtWindows::with_taskbar_icon(a, own.unwrap_or_else(|| winit::platform::windows::IconExtWindows::from_resource(1, None).ok()))
    };
    #[cfg(target_os = "linux")]
    let a = {
        let a = winit::platform::wayland::WindowAttributesExtWayland::with_name(a, "broccolino", "broccolino");
        winit::platform::x11::WindowAttributesExtX11::with_name(a, "broccolino", "broccolino")
    };
    a.with_window_icon(window_icon())
}

fn window_icon() -> Option<winit::window::Icon> {
    winit::window::Icon::from_rgba(service::picture(32, None), 32, 32).ok()
}

impl Shown {
    /// `false` when the view wants to be closed.
    fn draw(&mut self) -> bool {
        self.due = None;
        let input = self.state.take_egui_input(&self.window);
        let (view, mut height) = (&mut self.view, 0.0);
        let mut out = self.ctx.run_ui(input, |ui| height = frame(view.as_mut(), ui));
        self.state.handle_platform_output(&self.window, std::mem::take(&mut out.platform_output));
        let closing = out.viewport_output.values().flat_map(|v| &v.commands).any(|c| matches!(c, ViewportCommand::Close));
        let title = self.view.title();
        if title != self.title {
            self.window.set_title(&title);
            self.title = title;
        }
        if self.view.size().height.is_none() && (height - self.height).abs() >= 1.0 {
            self.height = height;
            let most = self.window.current_monitor().map_or(f64::MAX, |m| m.size().height as f64 / self.window.scale_factor() - 90.0);
            let _ = self.window.request_inner_size(LogicalSize::new(self.view.size().width as f64, (height.ceil() as f64).min(most)));
        }
        self.textures.load(&mut out.textures_delta);
        let all = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        let size = self.window.inner_size();
        if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            if self.surface.resize(w, h).is_ok() {
                if let Ok(mut b) = self.surface.buffer_mut() {
                    raster::draw(&mut b, size.width as usize, size.height as usize, out.pixels_per_point, theme::bg(), &all, &self.textures);
                    self.window.pre_present_notify();
                    let _ = b.present();
                }
            }
        }
        self.textures.free(&mut out.textures_delta);
        !closing
    }
}

impl ApplicationHandler<Event> for App {
    fn new_events(&mut self, _: &ActiveEventLoop, why: StartCause) {
        if !matches!(why, StartCause::Init) {
            let now = Instant::now();
            for w in self.windows.iter_mut().filter(|w| w.due.is_some_and(|d| d <= now)) {
                w.due = None;
                w.window.request_redraw();
            }
        }
    }

    fn resumed(&mut self, _: &ActiveEventLoop) {
        if self.tray && self.icon.is_none() {
            self.icon = Some(tray::Tray::new());
        }
    }

    fn user_event(&mut self, l: &ActiveEventLoop, e: Event) {
        match e {
            Event::Show(make) => {
                if let Err(e) = self.open(l, make()) {
                    eprintln!("{}", crate::i18n::error(&e));
                    if self.windows.is_empty() && !self.tray {
                        l.exit();
                    }
                }
            }
            Event::Repaint(id, wait) => {
                if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                    if wait.is_zero() {
                        w.window.request_redraw();
                    } else if let Some(at) = Instant::now().checked_add(wait) {
                        w.due = Some(w.due.map_or(at, |d| d.min(at)));
                    }
                }
            }
            Event::Access(e) => {
                use egui_winit::accesskit_winit::WindowEvent::*;
                if let Some(w) = self.windows.iter_mut().find(|w| w.window.id() == e.window_id) {
                    match e.window_event {
                        InitialTreeRequested => w.ctx.enable_accesskit(),
                        ActionRequested(a) => w.state.on_accesskit_action_request(a),
                        AccessibilityDeactivated => w.ctx.disable_accesskit(),
                    }
                    w.window.request_redraw();
                }
            }
            Event::Tray => {
                if let Some(i) = &mut self.icon {
                    i.refresh();
                }
                // The window with the state of the synchronization is among them.
                self.windows.iter().for_each(|w| w.window.request_redraw());
            }
            Event::Look => {
                if let Some(i) = &mut self.icon {
                    i.refresh();
                }
                for w in &self.windows {
                    theme::dress(&w.ctx);
                    w.window.set_window_icon(window_icon());
                    w.window.request_redraw();
                }
            }
            Event::Order(o) => service::obey(o),
            Event::Quit => {
                self.icon = None;
                l.exit();
            }
        }
    }

    fn window_event(&mut self, l: &ActiveEventLoop, id: WindowId, e: WindowEvent) {
        let Some(i) = self.windows.iter().position(|w| w.window.id() == id) else { return };
        let w = &mut self.windows[i];
        match e {
            WindowEvent::CloseRequested => return self.close(l, i),
            WindowEvent::RedrawRequested => {
                if !w.draw() {
                    self.close(l, i);
                }
                return;
            }
            WindowEvent::Focused(true) => {
                let ctx = w.ctx.clone();
                w.view.front(&ctx);
            }
            _ => {}
        }
        if w.state.on_window_event(&w.window, &e).repaint {
            w.window.request_redraw();
        }
    }

    fn about_to_wait(&mut self, l: &ActiveEventLoop) {
        let next = self.windows.iter().filter_map(|w| w.due).min();
        l.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests;
