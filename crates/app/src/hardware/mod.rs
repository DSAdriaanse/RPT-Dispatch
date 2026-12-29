// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! The RC-28, game controllers and the keyboard PTT, one at a time.
//!
//! One thread reads the controller and drives hardware PTT, sending it straight
//! to the engine so that it works with the window hidden or minimised. Knob and
//! F button actions go to the window to be carried out.

pub mod pad;
mod port;
pub mod rc28;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asld_client::Command;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::config::{Action, Dial, Hardware, Input};
use rc28::{Arbiter, Buttons, Detent, Leds, Press};

/// Something a hardware control asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Act(Action),
    /// Change the volume by this much.
    Volume(f32),
    /// The button pressed while one was being added.
    Learned(pad::Button),
}

/// What the controller is doing, for the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Off,
    /// Hardware control is off: other programs may use the RC-28.
    Released,
    Missing,
    Connected {
        sole: bool,
    },
    Failed(String),
}

/// Shared with the hardware thread.
#[derive(Default)]
pub struct Shared {
    /// Hardware control: the devices are ours, and may transmit.
    pub engaged: AtomicBool,
    /// Waiting for a controller button to add.
    pub learning: AtomicBool,
    controllers: Mutex<Vec<String>>,
    key_down: AtomicBool,
    /// For the lights.
    pub transmitting: AtomicBool,
    pub linked: AtomicBool,
    engine: Mutex<Option<Sender<Command>>>,
    settings: Mutex<Hardware>,
    status: Mutex<Status>,
    stop: AtomicBool,
}

/// The handle on the hardware thread: RC-28, game controller and hotkey.
pub struct Devices {
    pub shared: Arc<Shared>,
    pub events: Receiver<Event>,
    keys: Option<GlobalHotKeyManager>,
    hotkey: Option<HotKey>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Devices {
    /// Call on the main thread, which the system's hotkeys require. `wake` asks
    /// the window to look at the events.
    pub fn start(wake: impl Fn() + Send + 'static) -> Devices {
        let shared = Arc::new(Shared::default());
        let (sender, events) = mpsc::channel();
        let worker = shared.clone();
        let thread = std::thread::spawn(move || run(&worker, &sender, wake));
        let keys = GlobalHotKeyManager::new().ok();
        let pressed = shared.clone();
        // Only one hotkey is ever registered, so every event is for PTT.
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            pressed.key_down.store(event.state == HotKeyState::Pressed, Ordering::SeqCst);
        }));
        Devices { shared, events, keys, hotkey: None, thread: Some(thread) }
    }

    /// Pass new hardware settings to the thread.
    pub fn configure(&self, settings: &Hardware) {
        settings.clone_into(&mut self.shared.settings.lock().unwrap());
    }

    /// Register the PTT hotkey, replacing any other. `None` removes it.
    pub fn set_hotkey(&mut self, text: Option<&str>) -> Result<(), String> {
        let wanted = text.map(|t| t.parse::<HotKey>().map_err(|e| format!("Hotkey {t}: {e}"))).transpose()?;
        if wanted == self.hotkey {
            return Ok(());
        }
        let Some(keys) = &self.keys else {
            return wanted.map_or(Ok(()), |_| Err("Hotkeys are not available on this system".into()));
        };
        if let Some(old) = self.hotkey.take() {
            let _ = keys.unregister(old);
        }
        self.shared.key_down.store(false, Ordering::SeqCst);
        if let Some(new) = wanted {
            keys.register(new).map_err(|e| format!("Hotkey not set, another program may have it: {e}"))?;
            self.hotkey = Some(new);
        }
        Ok(())
    }

    /// Where hardware PTT goes; `None` while there is no engine.
    pub fn attach(&self, engine: Option<Sender<Command>>) {
        *self.shared.engine.lock().unwrap() = engine;
    }

    /// The names of the controllers being read.
    pub fn controllers(&self) -> Vec<String> {
        self.shared.controllers.lock().unwrap().clone()
    }

    /// How things stand with the chosen device.
    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }
}

impl Drop for Devices {
    /// Let the thread unkey and turn the lights off.
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

const TICK: Duration = Duration::from_millis(20);
/// How often a held PTT is confirmed to the engine.
const CONFIRM: Duration = Duration::from_millis(100);
const LOOK_FOR_DEVICE: Duration = Duration::from_secs(2);
/// Volume per unit of dial movement, on a scale of 0 to 2.
const VOLUME_STEP: f32 = 0.005;

/// The function given to a controller button.
fn bound(settings: &Hardware, button: &pad::Button) -> Action {
    let found = settings.controller.iter().find(|b| b.device == button.device && b.button == button.button);
    found.map_or(Action::None, |b| b.action)
}

/// The hardware thread: find the device, read it and report what was pressed.
fn run(shared: &Shared, events: &Sender<Event>, wake: impl Fn()) {
    let mut device: Option<port::Opened> = None;
    let mut looked: Option<Instant> = None;
    let mut sole_wanted = true;
    let (mut arbiter, mut buttons, mut detent) = (Arbiter::default(), Buttons::default(), Detent::default());
    let (mut ptt, mut f) = (false, [false; 2]);
    let (mut keyed, mut confirmed) = (false, Instant::now());
    let mut lights = None;
    let mut pads: Option<pad::Pads> = None;
    let mut pressed: BTreeSet<pad::Button> = BTreeSet::new();
    let mut buffer = [0; 64];

    let emit = |event: Event| {
        let _ = events.send(event);
        wake();
    };
    let report = |status: Status| {
        let mut current = shared.status.lock().unwrap();
        if *current != status {
            *current = status;
            drop(current);
            wake();
        }
    };

    while !shared.stop.load(Ordering::SeqCst) {
        let settings = shared.settings.lock().unwrap().clone();
        let engaged = shared.engaged.load(Ordering::SeqCst);
        let input = settings.input();
        if input != Input::Rc28 || !engaged || sole_wanted != settings.sole_use {
            sole_wanted = settings.sole_use;
            if let Some(mut open) = device.take() {
                let _ = open.port.write(&rc28::led_report(Leds::default()));
            }
            (ptt, f, lights, looked) = (false, [false; 2], None, None);
        }
        if input == Input::Off || input == Input::Keyboard {
            report(Status::Off);
        } else if !engaged {
            report(Status::Released);
        } else if input == Input::Rc28 && device.is_none() && looked.is_none_or(|t| t.elapsed() >= LOOK_FOR_DEVICE) {
            looked = Some(Instant::now());
            match port::open(settings.sole_use) {
                Some(Ok(open)) => {
                    report(Status::Connected { sole: open.sole });
                    device = Some(open);
                }
                Some(Err(e)) => report(Status::Failed(e.to_string())),
                None => report(Status::Missing),
            }
        }

        let mut dial = 0;
        match device.as_mut().map(|d| d.port.read(&mut buffer, TICK)) {
            Some(Ok(length)) => {
                if let Some(r) = rc28::parse(&buffer[..length]) {
                    (dial, ptt, f) = (r.dial, r.ptt, r.f);
                }
            }
            // Unplugged: everything counts as released.
            Some(Err(_)) => {
                (device, ptt, f, lights) = (None, false, [false; 2], None);
                report(Status::Missing);
            }
            None => std::thread::sleep(TICK),
        }

        // Controllers are read while in use, or while a button is being added.
        let learning = input == Input::Controller && shared.learning.load(Ordering::SeqCst);
        let mut talk = false;
        if input == Input::Controller && (engaged || learning) {
            let (names, held) = pads.get_or_insert_default().poll();
            if engaged {
                report(if names.is_empty() { Status::Missing } else { Status::Connected { sole: false } });
            }
            let mut current = shared.controllers.lock().unwrap();
            if *current != names {
                *current = names;
                drop(current);
                wake();
            } else {
                drop(current);
            }
            for button in held.difference(&pressed) {
                if learning {
                    if shared.learning.swap(false, Ordering::SeqCst) {
                        emit(Event::Learned(button.clone()));
                    }
                } else {
                    match bound(&settings, button) {
                        Action::None | Action::Talk => {}
                        action => emit(Event::Act(action)),
                    }
                }
            }
            talk = !learning && held.iter().any(|b| bound(&settings, b) == Action::Talk);
            pressed = held;
        } else if pads.take().is_some() {
            pressed.clear();
            shared.controllers.lock().unwrap().clear();
            wake();
        }

        let now = Instant::now();
        let has_hold = [settings.f1_hold != Action::None, settings.f2_hold != Action::None];
        for press in buttons.update(now, f, has_hold) {
            let action = match press {
                Press::Short(0) => settings.f1_press,
                Press::Short(_) => settings.f2_press,
                Press::Long(0) => settings.f1_hold,
                Press::Long(_) => settings.f2_hold,
            };
            if action != Action::None {
                emit(Event::Act(action));
            }
        }
        match settings.dial {
            Dial::Channel => match detent.turn(now, dial, settings.dial_travel) {
                1 => emit(Event::Act(Action::ChannelUp)),
                -1 => emit(Event::Act(Action::ChannelDown)),
                _ => {}
            },
            Dial::Volume if dial != 0 => emit(Event::Volume(dial as f32 * VOLUME_STEP)),
            Dial::Volume | Dial::Off => {}
        }

        let down = arbiter.update(now, engaged, [ptt || talk, shared.key_down.load(Ordering::SeqCst)]);
        if down != keyed || (down && now.duration_since(confirmed) >= CONFIRM) {
            (keyed, confirmed) = (down, now);
            if let Some(engine) = shared.engine.lock().unwrap().as_ref() {
                let _ = engine.send(Command::Hardware(down));
            }
        }

        if let Some(open) = device.as_mut() {
            let wanted = Leds {
                transmit: shared.transmitting.load(Ordering::SeqCst),
                f,
                link: shared.linked.load(Ordering::SeqCst),
            };
            if lights != Some(wanted) && open.port.write(&rc28::led_report(wanted)).is_ok() {
                lights = Some(wanted);
            }
        }
    }

    if keyed {
        if let Some(engine) = shared.engine.lock().unwrap().as_ref() {
            let _ = engine.send(Command::Hardware(false));
        }
    }
    if let Some(mut open) = device {
        let _ = open.port.write(&rc28::led_report(Leds::default()));
    }
}
