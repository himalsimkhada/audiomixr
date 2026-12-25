//! A plain window for egui: passes input in, draws when something changed, and
//! otherwise sleeps.

use crate::activity::{self, Work};
use crate::{
    raster::{Area, Canvas, Renderer},
    theme,
};
use egui::{Context, Ui, ViewportId};
use std::{
    num::NonZeroU32,
    rc::Rc,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::{StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, DeviceEvents, EventLoop, EventLoopProxy},
    platform::run_on_demand::EventLoopExtRunOnDemand,
    window::{Icon, Theme, Window, WindowId},
};

/// What the app wants done with its window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    Show,
    Minimize,
    Close,
}

pub trait Contents {
    /// Runs whenever the loop wakes up, even while minimised.
    fn poll(&mut self) -> Option<Request>;
    fn ui(&mut self, ui: &mut Ui);
}

/// Draw again at this time.
#[derive(Debug)]
pub struct Repaint(Instant);

pub type Loop = EventLoop<Repaint>;

pub fn new_loop() -> Result<Loop, String> {
    EventLoop::with_user_event()
        .build()
        .map_err(|e| e.to_string())
}

/// Shows the window and returns once it has closed.
pub fn run(events: &mut Loop, ctx: Context, contents: &mut dyn Contents) -> Result<(), String> {
    let proxy: EventLoopProxy<Repaint> = events.create_proxy();
    ctx.set_request_repaint_callback(move |info| {
        if let Some(at) = Instant::now().checked_add(info.delay) {
            let _ = proxy.send_event(Repaint(at));
        }
    });
    let mut handler = Handler {
        ctx,
        contents,
        open: None,
        renderer: Renderer::default(),
        next: None,
        small_change: false,
        mouse_moved: false,
        drawn: Instant::now(),
        copied_all: None,
        error: None,
    };
    events
        .run_app_on_demand(&mut handler)
        .map_err(|e| e.to_string())?;
    handler.error.map_or(Ok(()), Err)
}

struct Open {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    input: egui_winit::State,
}

/// Time between redraws: at most about 60 a second.
const FRAME: Duration = Duration::from_millis(16);
/// The same while the mouse only passes over the window, holding nothing.
const HOVER_FRAME: Duration = Duration::from_millis(33);

struct Handler<'a> {
    ctx: Context,
    contents: &'a mut dyn Contents,
    open: Option<Open>,
    renderer: Renderer,
    next: Option<Instant>,
    /// The next drawing was not asked for by Windows, so what is on the screen
    /// is still good.
    small_change: bool,
    /// The mouse has moved, and nothing more important has happened since.
    mouse_moved: bool,
    /// When the window was last drawn.
    drawn: Instant,
    /// When the whole picture was last copied to the screen, unless something
    /// may have disturbed it since.
    copied_all: Option<Instant>,
    error: Option<String>,
}

impl Open {
    fn new(event_loop: &ActiveEventLoop, ctx: &Context) -> Result<Self, String> {
        let icon = theme::window_icon();
        let attributes = Window::default_attributes()
            .with_title("AudioMixr")
            .with_window_icon(Icon::from_rgba(icon.rgba, icon.width, icon.height).ok())
            .with_theme(Some(Theme::Dark))
            .with_inner_size(LogicalSize::new(1040.0, 600.0))
            .with_min_inner_size(LogicalSize::new(860.0, 500.0))
            .with_visible(false); // until the first frame is drawn
        let window = Rc::new(
            event_loop
                .create_window(attributes)
                .map_err(|e| e.to_string())?,
        );
        let context = softbuffer::Context::new(window.clone()).map_err(|e| e.to_string())?;
        let surface =
            softbuffer::Surface::new(&context, window.clone()).map_err(|e| e.to_string())?;
        let input = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            Some(Theme::Dark),
            Some(1024), // keeps the picture of all letters small
        );
        Ok(Self {
            window,
            surface,
            input,
        })
    }
}

impl Handler<'_> {
    /// Every request to draw comes through here, except those from Windows. A
    /// mouse can report a thousand movements a second, and drawing each of them
    /// is a lot of work that nobody can see.
    fn schedule(&mut self, at: Instant) {
        let at = at.max(self.drawn + FRAME);
        self.next = Some(self.next.map_or(at, |next| next.min(at)));
    }

    /// Windows reports the mouse as often as this thread asks, which costs more
    /// than drawing does. While the thread sleeps, all movements become one.
    fn gather_mouse_moves(&mut self) {
        if std::mem::take(&mut self.mouse_moved) {
            let holding = self.ctx.input(|i| i.pointer.any_down());
            let frame = if holding { FRAME } else { HOVER_FRAME };
            std::thread::sleep(frame.saturating_sub(self.drawn.elapsed()));
        }
    }

    fn draw(&mut self) -> Result<(), String> {
        let Some(open) = &mut self.open else {
            return Ok(());
        };
        let size = open.window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(()); // minimised
        };
        self.next = None;
        self.drawn = Instant::now();

        let info = open
            .input
            .egui_input_mut()
            .viewports
            .entry(ViewportId::ROOT)
            .or_default();
        egui_winit::update_viewport_info(info, &self.ctx, &open.window, false);
        let input = open.input.take_egui_input(&open.window);
        let output = self.ctx.run_ui(input, |ui| self.contents.ui(ui));
        open.input
            .handle_platform_output(&open.window, output.platform_output);

        let mut textures = output.textures_delta;
        for (id, changes) in textures.set.drain() {
            for change in changes {
                self.renderer.update_texture(id, change);
            }
        }
        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        open.surface
            .resize(width, height)
            .map_err(|e| e.to_string())?;
        let mut buffer = open.surface.buffer_mut().map_err(|e| e.to_string())?;
        // Windows gives back the last picture; some systems start afresh.
        let holds_last = buffer.age() == 1;
        let mut canvas = Canvas {
            pixels: &mut buffer,
            width: size.width as usize,
            height: size.height as usize,
        };
        let areas =
            self.renderer
                .draw(&mut canvas, primitives, output.pixels_per_point, holds_last);
        open.window.pre_present_notify();
        // Copying only the changes is cheaper for Windows too. Once in a while
        // copy everything, in case something else disturbed the window.
        let recent = self
            .copied_all
            .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
        if std::mem::take(&mut self.small_change) && holds_last && recent {
            let areas: Vec<_> = areas.iter().filter_map(damage).collect();
            buffer.present_with_damage(&areas)
        } else {
            self.copied_all = Some(Instant::now());
            buffer.present()
        }
        .map_err(|e| e.to_string())?;
        for id in textures.free.drain() {
            self.renderer.free_texture(id);
        }

        let delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay);
        let delay = delay.unwrap_or(Duration::MAX);
        if let Some(at) = Instant::now().checked_add(delay) {
            self.schedule(at);
        }
        Ok(())
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: String) {
        self.error = Some(error);
        event_loop.exit();
    }
}

fn damage(area: &Area) -> Option<softbuffer::Rect> {
    Some(softbuffer::Rect {
        x: area.left as u32,
        y: area.top as u32,
        width: NonZeroU32::new((area.right - area.left) as u32)?,
        height: NonZeroU32::new((area.bottom - area.top) as u32)?,
    })
}

impl ApplicationHandler<Repaint> for Handler<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.open.is_some() {
            return;
        }
        // Every movement of the mouse a second time, in a form made for games.
        event_loop.listen_device_events(DeviceEvents::Never);
        match Open::new(event_loop, &self.ctx) {
            Ok(open) => {
                let window = open.window.clone();
                self.open = Some(open);
                if let Err(e) = activity::timed(Work::Redraw, || self.draw()) {
                    return self.fail(event_loop, e);
                }
                window.set_visible(true);
                window.request_redraw();
            }
            Err(e) => self.fail(event_loop, e),
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, Repaint(at): Repaint) {
        self.schedule(at);
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, _cause: StartCause) {}

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(open) = &mut self.open else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Err(e) = activity::timed(Work::Redraw, || self.draw()) {
                    self.fail(event_loop, e);
                }
            }
            event => {
                self.mouse_moved = matches!(event, WindowEvent::CursorMoved { .. });
                if self.mouse_moved {
                    activity::count(Work::Mouse);
                } else {
                    self.copied_all = None;
                }
                let response = open.input.on_window_event(&open.window, &event);
                if matches!(event, WindowEvent::Resized(_)) {
                    open.window.request_redraw();
                } else if response.repaint {
                    self.schedule(Instant::now());
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.gather_mouse_moves();
        let request = self.contents.poll();
        let Some(open) = &self.open else {
            return;
        };
        match request {
            Some(Request::Show) => {
                open.window.set_minimized(false);
                open.window.focus_window();
            }
            Some(Request::Minimize) => open.window.set_minimized(true),
            Some(Request::Close) => event_loop.exit(),
            None => {}
        }
        match self.next {
            Some(at) if at <= Instant::now() => {
                self.next = None;
                self.small_change = true;
                open.window.request_redraw();
                event_loop.set_control_flow(ControlFlow::Wait);
            }
            Some(at) => event_loop.set_control_flow(ControlFlow::WaitUntil(at)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}
