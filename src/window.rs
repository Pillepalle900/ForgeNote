//! Fenster und Ereignisschleife: verbindet winit (Fenster), egui (Oberfläche) und den CPU-Zeichner.
use std::{
    error::Error,
    num::NonZeroU32,
    rc::Rc,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use egui::{Context, ViewportBuilder, ViewportCommand, ViewportEvent, ViewportId, ViewportInfo, epaint::text::{FallbackRequest, FontProvider}};
use egui_system_font_provider::SystemFontProvider;
use egui_winit::{
    accesskit_winit,
    winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
        platform::windows::{IconExtWindows, WindowExtWindows},
        window::{Icon, Window, WindowId},
    },
};
use softbuffer::Surface;

use crate::{
    raster::{Canvas, Raster},
    ui::{App, BACKGROUND},
};

const FRAME: Duration = Duration::from_micros(16_600);

enum Wake {
    Repaint { at: Instant, pass: u64 },
    Access(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Wake {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Access(event)
    }
}

struct Shown {
    app: App,
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    input: egui_winit::State,
    info: ViewportInfo,
    raster: Raster,
    visible: bool,
}

struct Runner {
    ctx: Context,
    proxy: EventLoopProxy<Wake>,
    shown: Option<Shown>,
    next: Option<Instant>,
    last: Instant,
    error: Option<Box<dyn Error>>,
}

pub fn run() -> Result<(), Box<dyn Error>> {
    let events = EventLoop::<Wake>::with_user_event().build()?;
    let proxy = events.create_proxy();
    let ctx = Context::default();
    let wake = proxy.clone();
    // egui ist während dieses Aufrufs gesperrt: hier nur weiterreichen, nichts abfragen.
    ctx.set_request_repaint_callback(move |info| {
        if let Some(at) = Instant::now().checked_add(info.delay) {
            let _ = wake.send_event(Wake::Repaint { at, pass: info.current_cumulative_pass_nr });
        }
    });
    // Schriften für z. B. Japanisch: Windows wird erst danach gefragt, wenn ein Zeichen fehlt.
    static SYSTEM_FONTS: LazyLock<SystemFontProvider> = LazyLock::new(SystemFontProvider::new);
    ctx.add_font_provider(Arc::new(|request: &FallbackRequest<'_>| SYSTEM_FONTS.font_for(request)));
    // Kleine Kreise als echte Dreiecke statt skalierter Bilder: der Zeichner filtert Texturen nicht.
    ctx.options_mut(|o| o.tessellation_options.prerasterized_discs = false);

    let mut runner = Runner { ctx, proxy, shown: None, next: None, last: Instant::now(), error: None };
    events.run_app(&mut runner)?;
    runner.error.map_or(Ok(()), Err)
}

impl Runner {
    fn open(&self, events: &ActiveEventLoop) -> Result<Shown, Box<dyn Error>> {
        let builder = ViewportBuilder::default().with_title("ForgeNote").with_inner_size([1180.0, 760.0]).with_min_inner_size([560.0, 360.0]).with_visible(false);
        let window = Rc::new(egui_winit::create_window(&self.ctx, events, &builder)?);
        // Das Icon steckt schon als Ressource 1 in der EXE.
        let icon = Icon::from_resource(1, None).ok();
        window.set_window_icon(icon.clone());
        window.set_taskbar_icon(icon);
        let surface = Surface::new(&softbuffer::Context::new(window.clone())?, window.clone())?;
        let scale = Some(window.scale_factor() as f32);
        // 1024 ist die kleinste Breite, die egui für seine Schrift-Textur erlaubt.
        let mut input = egui_winit::State::new(self.ctx.clone(), ViewportId::ROOT, events, scale, window.theme(), Some(1024));
        input.init_accesskit(events, &window, self.proxy.clone());
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        Ok(Shown { app: App::new(&self.ctx), window, surface, input, info, raster: Raster::default(), visible: false })
    }

    fn frame(&mut self, events: &ActiveEventLoop) {
        self.next = None;
        self.last = Instant::now();
        if let Some(shown) = &mut self.shown {
            match shown.frame(&self.ctx) {
                Ok(true) => {}
                Ok(false) => events.exit(),
                Err(e) => {
                    self.error = Some(e);
                    events.exit();
                }
            }
        }
    }

    fn wake_at(&mut self, at: Instant) {
        self.next = Some(self.next.map_or(at, |next| next.min(at)));
    }
}

impl Shown {
    /// Ein Bild: Eingaben -> Oberfläche -> Dreiecke -> Pixel. `false` = Fenster schließen.
    fn frame(&mut self, ctx: &Context) -> Result<bool, Box<dyn Error>> {
        let Self { app, window, surface, input, info, raster, visible } = self;
        egui_winit::update_viewport_info(info, ctx, window, false);
        let mut raw = input.take_egui_input(window);
        raw.viewports.insert(ViewportId::ROOT, info.clone());
        info.events.clear();
        let closing = raw.viewport().close_requested();

        let size = window.inner_size();
        let commands = if let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
            let output = ctx.run_ui(raw, |ui| {
                app.logic(ui.ctx());
                app.ui(ui);
            });
            input.handle_platform_output(window, output.platform_output);
            let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
            surface.resize(width, height)?;
            let mut pixels = surface.buffer_mut()?;
            let mut canvas = Canvas { pixels: &mut pixels, width: size.width as usize, height: size.height as usize };
            raster.paint(&mut canvas, BACKGROUND, output.pixels_per_point, output.textures_delta, &primitives);
            pixels.present()?;
            // Erst zeigen, wenn etwas zu sehen ist: kein weißes Aufblitzen beim Start.
            if !std::mem::replace(visible, true) {
                window.set_visible(true);
                window.focus_window();
            }
            output.viewport_output.into_iter().flat_map(|(_, viewport)| viewport.commands).collect()
        } else {
            // Minimiert: nur speichern und Vault abgleichen.
            ctx.run_logic(&raw, |ctx| app.logic(ctx)).viewport_commands.into_iter().flat_map(|(_, commands)| commands).collect::<Vec<_>>()
        };
        let stay = !closing || commands.contains(&ViewportCommand::CancelClose);
        egui_winit::process_viewport_commands(ctx, info, commands, window, &mut Vec::new());
        Ok(stay)
    }
}

impl ApplicationHandler<Wake> for Runner {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.shown.is_none() {
            match self.open(events) {
                Ok(shown) => self.shown = Some(shown),
                Err(e) => {
                    self.error = Some(e);
                    events.exit();
                }
            }
            self.frame(events);
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(shown) = &mut self.shown else { return };
        match event {
            WindowEvent::RedrawRequested => self.frame(events),
            WindowEvent::CloseRequested => {
                shown.info.events.push(ViewportEvent::Close);
                self.frame(events);
            }
            event => {
                let response = shown.input.on_window_event(&shown.window, &event);
                if matches!(event, WindowEvent::Resized(_)) {
                    shown.window.request_redraw();
                } else if response.repaint {
                    self.wake_at(Instant::now());
                }
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, wake: Wake) {
        match wake {
            // Anfragen, die ein inzwischen gezeichnetes Bild schon erledigt hat, nicht wiederholen.
            Wake::Repaint { at, pass } if self.ctx.cumulative_pass_nr() <= pass + 1 => self.wake_at(at),
            Wake::Repaint { .. } => {}
            Wake::Access(event) => {
                match event.window_event {
                    accesskit_winit::WindowEvent::InitialTreeRequested => self.ctx.enable_accesskit(),
                    accesskit_winit::WindowEvent::AccessibilityDeactivated => self.ctx.disable_accesskit(),
                    accesskit_winit::WindowEvent::ActionRequested(request) => {
                        if let Some(shown) = &mut self.shown {
                            shown.input.on_accesskit_action_request(request);
                        }
                    }
                }
                self.wake_at(Instant::now());
            }
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        // Höchstens 60 Bilder pro Sekunde, und gar keins, solange sich nichts ändert.
        if self.next.is_some_and(|next| next.max(self.last + FRAME) <= Instant::now()) {
            self.frame(events);
        }
        events.set_control_flow(self.next.map_or(ControlFlow::Wait, |next| ControlFlow::WaitUntil(next.max(self.last + FRAME))));
    }
}
