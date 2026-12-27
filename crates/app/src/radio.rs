//! The simulated radio: its live screen, keys, sticks and channel outputs.

use std::{cell::Cell, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    component::{ActiveTheme as _, Disableable as _, Sizable as _, button::Button, h_flex, v_flex},
    prelude::*,
    *,
};
use model::SWITCHES;
use simulator::{Config, Key, Simulator, SwitchPosition};

const MODULE: &str = "edgetx-tx16s-simulator.wasm";
const STICK: f32 = 110.;
const SHOWN_CHANNELS: usize = 8;

const KEYS: [(&str, Key); 7] = [
    ("SYS", Key::System),
    ("MDL", Key::Model),
    ("TELE", Key::Telemetry),
    ("PAGE<", Key::PageUp),
    ("PAGE>", Key::PageDown),
    ("RTN", Key::Exit),
    ("ENTER", Key::Enter),
];

/// The knobs and sliders, with their places in the firmware's list of analog
/// inputs. The four sticks come first in that list.
const SLIDERS: [(&str, usize); 4] = [("S1", 4), ("S2", 6), ("LS", 7), ("RS", 8)];
const BUTTONS_INPUT: usize = 5;
/// The one switch that springs back up when released.
const MOMENTARY: &str = "SH";

fn module_path() -> PathBuf {
    if let Some(path) = std::env::var_os("COMPANION_SIMULATOR") {
        return path.into();
    }
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("simulator").join(MODULE)))
        .filter(|path| path.exists());
    installed.unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/simulator")
            .join(MODULE)
    })
}

/// The SD card to use until someone opens one. It is kept between runs.
pub fn sd_card() -> std::io::Result<PathBuf> {
    let path = match std::env::var_os("COMPANION_SD_CARD") {
        Some(path) => path.into(),
        None => std::env::temp_dir().join("companion-rs").join("tx16s"),
    };
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

/// Where a stick is, from -1 to 1 on each axis, with up positive.
#[derive(Clone, Copy, Default)]
struct Stick {
    x: f32,
    y: f32,
}

#[derive(Clone, Copy)]
enum Dragged {
    Stick(usize),
    Slider(usize),
}

type Area = Rc<Cell<Bounds<Pixels>>>;

pub struct RadioView {
    /// The folder that the radio uses as its SD card.
    card: Option<PathBuf>,
    simulator: Option<Simulator>,
    error: Option<String>,
    screen: Option<Arc<RenderImage>>,
    screen_size: (u32, u32),
    sequence: u64,
    channels: Vec<i16>,
    touching: bool,
    screen_area: Area,
    sticks: [Stick; 2],
    stick_areas: [Area; 2],
    switches: [SwitchPosition; SWITCHES.len()],
    /// From -1 to 1, in the order of `SLIDERS`.
    sliders: [f32; SLIDERS.len()],
    slider_areas: [Area; SLIDERS.len()],
    /// Which of the six buttons is pressed, from 0.
    button: u8,
    dragging: Option<Dragged>,
    /// The momentary switch, while it is held down.
    held_switch: Option<usize>,
    held: Option<Key>,
    _refresh: Option<Task<()>>,
}

impl RadioView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            card: sd_card().ok(),
            simulator: None,
            error: None,
            screen: None,
            screen_size: (480, 272),
            sequence: 0,
            channels: Vec::new(),
            touching: false,
            screen_area: Area::default(),
            // The throttle rests at the bottom, as on a real radio.
            sticks: [Stick { x: 0., y: -1. }, Stick::default()],
            stick_areas: Default::default(),
            switches: Default::default(),
            sliders: Default::default(),
            slider_areas: Default::default(),
            button: 0,
            dragging: None,
            held_switch: None,
            held: None,
            _refresh: None,
        };
        this.start(window, cx);
        this
    }

    /// Whether the simulator is between running and stopped. It must not be
    /// stopped or started then, as only one can run at a time.
    pub fn is_busy(&self) -> bool {
        self.simulator.is_none() && self.error.is_none()
    }

    /// Switches the radio off. It saves its settings before the task ends.
    pub fn stop(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self._refresh = None;
        self.error = None;
        let simulator = self.simulator.take();
        cx.notify();
        cx.background_executor()
            .spawn(async move { drop(simulator) })
    }

    /// Puts in another SD card. The radio must be off.
    pub fn set_card(&mut self, card: PathBuf) {
        self.card = Some(card);
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stopped = self.stop(cx);
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            stopped.await;
            let _ = this.update_in(cx, |this, window, cx| this.start(window, cx));
        }));
    }

    /// Switches the radio on, after [`RadioView::stop`] has finished.
    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.sequence = 0;
        let card = self.card.clone();
        self._refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let started = cx
                .background_executor()
                .spawn(async move {
                    let sd_card = card.ok_or("The simulated SD card can't be opened")?;
                    Simulator::start(Config {
                        module: module_path(),
                        sd_card,
                    })
                    .map_err(|e| e.to_string())
                })
                .await;
            let running = this.update(cx, |this, cx| {
                match started {
                    Ok(simulator) => this.simulator = Some(simulator),
                    Err(error) => this.error = Some(error),
                }
                this.send_controls();
                cx.notify();
                this.simulator.is_some()
            });
            if !matches!(running, Ok(true)) {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if this
                    .update_in(cx, |this, window, cx| this.refresh(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(simulator) = &self.simulator else {
            return;
        };
        if let Some(frame) = simulator.frame_after(self.sequence) {
            self.sequence = frame.sequence;
            self.screen_size = (frame.width, frame.height);
            // GPUI expects BGRA in the image's RGBA container.
            if let Some(buffer) =
                image::RgbaImage::from_raw(frame.width, frame.height, frame.to_bgra())
            {
                let next = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                if let Some(old) = self.screen.replace(next) {
                    // Otherwise every frame would stay in GPU memory.
                    let _ = window.drop_image(old);
                }
                cx.notify();
            }
        }
        let channels = simulator.channels();
        if channels != self.channels {
            self.channels = channels;
            cx.notify();
        }
    }

    /// Tells a newly started radio where everything is.
    fn send_controls(&self) {
        self.send_sticks();
        self.send_sliders();
        for index in 0..self.switches.len() {
            self.send_switch(index);
        }
    }

    fn send_switch(&self, index: usize) {
        if let Some(simulator) = &self.simulator {
            simulator.set_switch(index as u8, self.switches[index]);
        }
    }

    fn send_sliders(&self) {
        let Some(simulator) = &self.simulator else {
            return;
        };
        for ((_, input), value) in SLIDERS.into_iter().zip(self.sliders) {
            simulator.set_analog(input, (value * 1024.) as i16);
        }
        let button = f32::from(self.button) / 5. * 2. - 1.;
        simulator.set_analog(BUTTONS_INPUT, (button * 1024.).round() as i16);
    }

    fn set_switch(&mut self, index: usize, position: SwitchPosition, cx: &mut Context<Self>) {
        self.switches[index] = position;
        self.send_switch(index);
        cx.notify();
    }

    fn move_slider(&mut self, index: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let area = self.slider_areas[index].get();
        if area.size.width <= px(0.) || area.size.height <= px(0.) {
            return;
        }
        let value = if area.size.height > area.size.width {
            1. - (position.y - area.origin.y) / area.size.height * 2.
        } else {
            (position.x - area.origin.x) / area.size.width * 2. - 1.
        };
        // The middle is easy to find, as on the radio.
        self.sliders[index] = if value.abs() < 0.05 {
            0.
        } else {
            value.clamp(-1., 1.)
        };
        self.send_sliders();
        cx.notify();
    }

    fn send_sticks(&self) {
        let Some(simulator) = &self.simulator else {
            return;
        };
        let raw = |v: f32| (v * 1024.) as i16;
        let [left, right] = self.sticks;
        // The firmware's order: left across, left up, right up, right across.
        for (index, value) in [left.x, left.y, right.y, right.x].into_iter().enumerate() {
            simulator.set_analog(index, raw(value));
        }
    }

    fn touch(&mut self, position: Point<Pixels>) {
        let area = self.screen_area.get();
        let Some(simulator) = &self.simulator else {
            return;
        };
        if area.size.width <= px(0.) || area.size.height <= px(0.) {
            return;
        }
        let (width, height) = self.screen_size;
        let x = (position.x - area.origin.x) / area.size.width * width as f32;
        let y = (position.y - area.origin.y) / area.size.height * height as f32;
        simulator.touch_down(
            x.clamp(0., width as f32 - 1.) as i16,
            y.clamp(0., height as f32 - 1.) as i16,
        );
    }

    fn move_stick(&mut self, index: usize, position: Point<Pixels>, cx: &mut Context<Self>) {
        let area = self.stick_areas[index].get();
        if area.size.width <= px(0.) || area.size.height <= px(0.) {
            return;
        }
        self.sticks[index] = Stick {
            x: ((position.x - area.origin.x) / area.size.width * 2. - 1.).clamp(-1., 1.),
            y: (1. - (position.y - area.origin.y) / area.size.height * 2.).clamp(-1., 1.),
        };
        self.send_sticks();
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.touching)
            && let Some(simulator) = &self.simulator
        {
            simulator.touch_up();
        }
        if let Some(key) = self.held.take()
            && let Some(simulator) = &self.simulator
        {
            simulator.set_key(key, false);
        }
        if let Some(index) = self.held_switch.take() {
            self.set_switch(index, SwitchPosition::Up, cx);
        }
        if let Some(Dragged::Stick(index)) = self.dragging.take() {
            // The sticks spring back, except for the throttle's height.
            self.sticks[index].x = 0.;
            if index == 1 {
                self.sticks[index].y = 0.;
            }
            self.send_sticks();
            cx.notify();
        }
    }

    fn render_screen(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (width, height) = self.screen_size;
        let area = self.screen_area.clone();
        div()
            .id("radio-screen")
            .relative()
            .w(px(width as f32))
            .h(px(height as f32))
            .flex_none()
            .bg(black())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.touching = true;
                    this.touch(event.position);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta = event.delta.pixel_delta(px(20.)).y;
                if let Some(simulator) = &this.simulator
                    && delta != px(0.)
                {
                    simulator.rotate(if delta > px(0.) { -1 } else { 1 });
                }
                cx.stop_propagation();
            }))
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(
                self.screen
                    .clone()
                    .map(|screen| img(ImageSource::Render(screen)).size_full()),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .absolute()
                        .size_full()
                        .p_4()
                        .text_color(white())
                        .child(format!("The simulator did not start: {error}")),
                )
            })
    }

    fn render_stick(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let stick = self.sticks[index];
        let area = self.stick_areas[index].clone();
        let knob = 18.;
        let travel = STICK - knob;
        div()
            .id(("stick", index))
            .relative()
            .size(px(STICK))
            .flex_none()
            .rounded(px(8.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.dragging = Some(Dragged::Stick(index));
                    this.move_stick(index, event.position, cx);
                }),
            )
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left(px((stick.x + 1.) / 2. * travel))
                    .top(px((1. - stick.y) / 2. * travel))
                    .size(px(knob))
                    .rounded_full()
                    .bg(cx.theme().primary),
            )
    }

    fn render_switch(&self, index: usize, cx: &mut Context<Self>) -> Div {
        let (name, has_middle) = SWITCHES[index];
        let mut positions = vec![(SwitchPosition::Up, "↑"), (SwitchPosition::Down, "↓")];
        if has_middle {
            positions.insert(1, (SwitchPosition::Middle, "-"));
        }
        control(name).child(
            choices(cx).children(positions.into_iter().map(|(position, label)| {
                choice(label, self.switches[index] == position, cx).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if name == MOMENTARY && position == SwitchPosition::Down {
                            this.held_switch = Some(index);
                        }
                        this.set_switch(index, position, cx);
                    }),
                )
            })),
        )
    }

    fn render_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        control("6POS").child(choices(cx).children((0..6u8).map(|button| {
            let label = ["1", "2", "3", "4", "5", "6"][usize::from(button)];
            choice(label, self.button == button, cx).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.button = button;
                    this.send_sliders();
                    cx.notify();
                }),
            )
        })))
    }

    fn render_slider(
        &self,
        index: usize,
        vertical: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let area = self.slider_areas[index].clone();
        let along = (self.sliders[index] + 1.) / 2.;
        let knob = 10.;
        div()
            .id(("slider", index))
            .relative()
            .flex_none()
            .map(|this| match vertical {
                true => this.w(px(16.)).h(px(STICK - 20.)),
                false => this.w(px(120.)).h(px(20.)),
            })
            .rounded(px(4.))
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.dragging = Some(Dragged::Slider(index));
                    this.move_slider(index, event.position, cx);
                }),
            )
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div().absolute().rounded(px(3.)).bg(cx.theme().primary).map(
                    |this| match vertical {
                        true => this
                            .w_full()
                            .h(px(knob))
                            .top(px((1. - along) * (STICK - 22. - knob))),
                        false => this.h_full().w(px(knob)).left(px(along * (118. - knob))),
                    },
                ),
            )
    }

    fn render_channel(&self, index: usize, cx: &App) -> impl IntoElement {
        let value = self.channels.get(index).copied().unwrap_or(0);
        let fraction = (value as f32 / 1024.).clamp(-1., 1.);
        h_flex()
            .gap_2()
            .text_xs()
            .child(div().w(px(30.)).child(format!("CH{}", index + 1)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .h(px(8.))
                    .rounded(px(2.))
                    .bg(cx.theme().muted)
                    .child(
                        div()
                            .absolute()
                            .h_full()
                            .left(relative(0.5 + fraction.min(0.) / 2.))
                            .w(relative(fraction.abs() / 2.))
                            .bg(cx.theme().primary),
                    ),
            )
            .child(
                div()
                    .w(px(44.))
                    .text_right()
                    .child(format!("{:.0}%", value as f32 / 10.24)),
            )
    }
}

/// A labelled control.
fn control(label: &'static str) -> Div {
    v_flex().gap_1().items_center().text_xs().child(label)
}

/// A frame for a row of [`choice`]s.
fn choices(cx: &App) -> Div {
    h_flex()
        .rounded(px(4.))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
}

fn choice(label: &'static str, chosen: bool, cx: &App) -> Div {
    div()
        .w(px(17.))
        .h(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(chosen, |this| {
            this.bg(cx.theme().primary)
                .text_color(cx.theme().primary_foreground)
        })
        .child(label)
}

impl Render for RadioView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = match (&self.simulator, &self.error) {
            (Some(_), _) => "Running",
            (None, Some(_)) => "Stopped",
            (None, None) => "Starting…",
        };
        v_flex()
            .id("radio")
            .gap_3()
            .flex_none()
            // Dragging continues when the pointer leaves the control.
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                if this.touching {
                    this.touch(event.position);
                }
                match this.dragging {
                    Some(Dragged::Stick(index)) => this.move_stick(index, event.position, cx),
                    Some(Dragged::Slider(index)) => this.move_slider(index, event.position, cx),
                    None => {}
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.release(cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.release(cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("RadioMaster TX16S"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(status),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("restart")
                            .small()
                            .label("Restart")
                            .disabled(self.is_busy())
                            .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
                    ),
            )
            .child(self.render_screen(cx))
            .child(
                h_flex()
                    .gap_1()
                    .justify_between()
                    .children(KEYS.map(|(label, key)| {
                        // The firmware samples keys, so it needs to see them held
                        // until the button is released.
                        div()
                            .id(label)
                            .capture_any_mouse_down(cx.listener(
                                move |this, event: &MouseDownEvent, _, _| {
                                    if event.button == MouseButton::Left
                                        && let Some(simulator) = &this.simulator
                                    {
                                        simulator.set_key(key, true);
                                        this.held = Some(key);
                                    }
                                },
                            ))
                            .child(Button::new(label).outline().small().label(label))
                    })),
            )
            .child(
                h_flex()
                    .justify_between()
                    .children((0..SWITCHES.len()).map(|i| self.render_switch(i, cx))),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(control("S1").child(self.render_slider(0, false, cx)))
                    .child(self.render_buttons(cx))
                    .child(control("S2").child(self.render_slider(1, false, cx))),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(control("LS").child(self.render_slider(2, true, cx)))
                    .child(self.render_stick(0, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .children((0..SHOWN_CHANNELS).map(|i| self.render_channel(i, cx))),
                    )
                    .child(self.render_stick(1, cx))
                    .child(control("RS").child(self.render_slider(3, true, cx))),
            )
    }
}
