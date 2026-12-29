// SPDX-FileCopyrightText: 2026 David Adriaanse, K6DSA
// SPDX-License-Identifier: GPL-3.0-or-later

//! Buttons on game controllers, button boxes and foot switches.
//!
//! Each system is asked in the way that keeps reporting while another window
//! has the focus. Controllers are only read, never taken from other programs.

use std::collections::{BTreeMap, BTreeSet};

/// Button numbers from here up are the directions of a hat or D-pad.
const HAT: u32 = 1 << 24;

/// One button on one controller.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Button {
    pub device: String,
    pub button: u32,
}

/// What to call a button on screen.
pub fn label(button: u32) -> String {
    match button {
        HAT => "D-pad up".into(),
        b if b == HAT + 1 => "D-pad right".into(),
        b if b == HAT + 2 => "D-pad down".into(),
        b if b == HAT + 3 => "D-pad left".into(),
        // macOS reports a usage page and number; page 9 is the buttons.
        b if b >> 16 == 9 => format!("Button {}", b & 0xFFFF),
        b if b >= 1 << 16 => format!("Input {}", b & 0xFFFF),
        b => format!("Button {}", b + 1),
    }
}

/// The buttons held on one controller.
pub struct Device {
    pub name: String,
    pub held: BTreeSet<u32>,
}

/// Every connected controller.
#[derive(Default)]
pub struct Pads {
    system: system::System,
    /// Buttons already down when first seen. They count once released, so a
    /// latched switch cannot transmit just by being connected.
    stale: BTreeMap<usize, BTreeSet<u32>>,
}

impl Pads {
    /// The names of the controllers and the buttons now held.
    pub fn poll(&mut self) -> (Vec<String>, BTreeSet<Button>) {
        let devices = self.system.poll();
        fresh(&mut self.stale, &devices)
    }
}

/// Work out which buttons have newly been pressed, ignoring any already held.
fn fresh(
    stale: &mut BTreeMap<usize, BTreeSet<u32>>,
    devices: &BTreeMap<usize, Device>,
) -> (Vec<String>, BTreeSet<Button>) {
    stale.retain(|key, _| devices.contains_key(key));
    let mut held = BTreeSet::new();
    let mut names = Vec::new();
    for (&key, device) in devices {
        let ignored = stale.entry(key).or_insert_with(|| device.held.clone());
        ignored.retain(|b| device.held.contains(b));
        for &button in device.held.difference(ignored) {
            held.insert(Button { device: device.name.clone(), button });
        }
        names.push(device.name.clone());
    }
    (names, held)
}

#[cfg(target_os = "linux")]
mod system {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::File;
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::{Duration, Instant};

    use super::{Device, HAT};

    const O_NONBLOCK: i32 = 0o4000;

    /// The kernel's joystick devices, `/dev/input/js*`.
    #[derive(Default)]
    pub struct System {
        open: BTreeMap<usize, (File, String, BTreeSet<u32>)>,
        looked: Option<Instant>,
    }

    impl System {
        pub fn poll(&mut self) -> BTreeMap<usize, Device> {
            if self.looked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                self.looked = Some(Instant::now());
                for n in 0..32 {
                    if self.open.contains_key(&n) {
                        continue;
                    }
                    let file = File::options().read(true).custom_flags(O_NONBLOCK).open(format!("/dev/input/js{n}"));
                    if let Ok(file) = file {
                        let name = std::fs::read_to_string(format!("/sys/class/input/js{n}/device/name"));
                        let name = name.map_or_else(|_| format!("Joystick {}", n + 1), |s| s.trim().to_string());
                        self.open.insert(n, (file, name, BTreeSet::new()));
                    }
                }
            }
            self.open.retain(|_, (file, _, held)| {
                let mut event = [0; 8];
                loop {
                    match file.read(&mut event) {
                        Ok(8) => apply(held, event),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => return true,
                        // Unplugged.
                        _ => return false,
                    }
                }
            });
            let device =
                |(_, name, held): &(File, String, BTreeSet<u32>)| Device { name: name.clone(), held: held.clone() };
            self.open.iter().map(|(&n, open)| (n, device(open))).collect()
        }
    }

    /// One `js_event`: time, value, type and number.
    pub fn apply(held: &mut BTreeSet<u32>, event: [u8; 8]) {
        let value = i16::from_le_bytes([event[4], event[5]]);
        let mut set = |button: u32, down: bool| {
            if down {
                held.insert(button);
            } else {
                held.remove(&button);
            }
        };
        // The top bit marks the state reported on opening.
        match (event[6] & 0x7F, event[7]) {
            (1, number) => set(u32::from(number), value != 0),
            // The usual axes of a hat: 6 is left and right, 7 up and down.
            (2, 6) => {
                set(HAT + 1, value > 16_000);
                set(HAT + 3, value < -16_000);
            }
            (2, 7) => {
                set(HAT + 2, value > 16_000);
                set(HAT, value < -16_000);
            }
            _ => {}
        }
    }
}

#[cfg(windows)]
mod system {
    use std::collections::{BTreeMap, BTreeSet};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Media::Multimedia::{
        joyGetDevCapsW, joyGetNumDevs, joyGetPosEx, JOYCAPSW, JOYERR_NOERROR, JOYINFOEX,
    };

    use super::{Device, HAT};

    const JOY_RETURNPOV: u32 = 0x40;
    const JOY_RETURNBUTTONS: u32 = 0x80;

    /// The multimedia joystick interface, which any controller Windows lists
    /// under "Game controllers" answers.
    #[derive(Default)]
    pub struct System {
        names: BTreeMap<usize, String>,
        looked: Option<Instant>,
    }

    /// The buttons now down on one controller, or `None` if it is not there.
    fn read(id: usize) -> Option<BTreeSet<u32>> {
        // SAFETY: a plain structure of integers, sized as the call expects.
        let mut info: JOYINFOEX = unsafe { std::mem::zeroed() };
        info.dwSize = size_of::<JOYINFOEX>() as u32;
        info.dwFlags = JOY_RETURNBUTTONS | JOY_RETURNPOV;
        info.dwPOV = 0xFFFF;
        // SAFETY: `info` is valid for writing for the whole call.
        if unsafe { joyGetPosEx(id as u32, &mut info) } != JOYERR_NOERROR {
            return None;
        }
        let buttons = info.dwButtons;
        let mut held: BTreeSet<u32> = (0..32).filter(|b| buttons & (1 << b) != 0).collect();
        // Hundredths of a degree clockwise from up; diagonals hold two.
        let angle = info.dwPOV;
        if angle < 36_000 {
            for direction in 0..4 {
                let away = (angle + 36_000 - direction * 9000) % 36_000;
                if away <= 4500 || away >= 31_500 {
                    held.insert(HAT + direction);
                }
            }
        }
        Some(held)
    }

    /// The controller's product name.
    fn name(id: usize) -> String {
        // SAFETY: a plain structure of integers.
        let mut caps: JOYCAPSW = unsafe { std::mem::zeroed() };
        // SAFETY: `caps` is valid for writing and its size is passed.
        if unsafe { joyGetDevCapsW(id, &mut caps, size_of::<JOYCAPSW>() as u32) } != JOYERR_NOERROR {
            return format!("Controller {}", id + 1);
        }
        let (vendor, product) = (caps.wMid, caps.wPid);
        // This interface names everything alike, so ask the USB device.
        let found = hidapi::HidApi::new().ok().and_then(|api| {
            let mut all = api.device_list().filter(|d| d.vendor_id() == vendor && d.product_id() == product);
            all.find_map(|d| d.product_string().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
        });
        found.unwrap_or_else(|| format!("Controller {vendor:04X}:{product:04X}"))
    }

    impl System {
        pub fn poll(&mut self) -> BTreeMap<usize, Device> {
            // Asking after an absent controller is slow, so do it seldom.
            if self.looked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                self.looked = Some(Instant::now());
                // SAFETY: takes nothing.
                for id in 0..unsafe { joyGetNumDevs() } as usize {
                    if !self.names.contains_key(&id) && read(id).is_some() {
                        self.names.insert(id, name(id));
                    }
                }
            }
            let mut devices = BTreeMap::new();
            self.names.retain(|&id, name| match read(id) {
                Some(held) => {
                    devices.insert(id, Device { name: name.clone(), held });
                    true
                }
                None => false,
            });
            devices
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::collections::{BTreeMap, BTreeSet};

    use gilrs::{Button, EventType, Gilrs};

    use super::{Device, HAT};

    pub struct System {
        gilrs: Option<Gilrs>,
        devices: BTreeMap<usize, Device>,
    }

    impl Default for System {
        fn default() -> Self {
            System { gilrs: Gilrs::new().ok(), devices: BTreeMap::new() }
        }
    }

    impl System {
        pub fn poll(&mut self) -> BTreeMap<usize, Device> {
            let Some(gilrs) = self.gilrs.as_mut() else { return BTreeMap::new() };
            while let Some(event) = gilrs.next_event() {
                let id = usize::from(event.id);
                let number = |button: Button, code: u32| match button {
                    Button::DPadUp => HAT,
                    Button::DPadRight => HAT + 1,
                    Button::DPadDown => HAT + 2,
                    Button::DPadLeft => HAT + 3,
                    _ => code,
                };
                match event.event {
                    EventType::ButtonPressed(button, code) => {
                        let name = gilrs.gamepad(event.id).name().to_string();
                        let device = self.devices.entry(id).or_insert(Device { name, held: BTreeSet::new() });
                        device.held.insert(number(button, code.into_u32()));
                    }
                    EventType::ButtonReleased(button, code) => {
                        if let Some(device) = self.devices.get_mut(&id) {
                            device.held.remove(&number(button, code.into_u32()));
                        }
                    }
                    EventType::Disconnected => {
                        self.devices.remove(&id);
                    }
                    _ => {}
                }
            }
            // List controllers before their first press. An empty set first
            // means that press is not taken for one already held.
            for (id, pad) in gilrs.gamepads() {
                let name = pad.name().to_string();
                self.devices.entry(usize::from(id)).or_insert(Device { name, held: BTreeSet::new() });
            }
            self.devices.iter().map(|(&id, d)| (id, Device { name: d.name.clone(), held: d.held.clone() })).collect()
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod system {
    #[derive(Default)]
    pub struct System;

    impl System {
        pub fn poll(&mut self) -> std::collections::BTreeMap<usize, super::Device> {
            Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(held: &[u32]) -> BTreeMap<usize, Device> {
        BTreeMap::from([(0, Device { name: "Pad".into(), held: held.iter().copied().collect() })])
    }

    fn buttons(stale: &mut BTreeMap<usize, BTreeSet<u32>>, held: &[u32]) -> Vec<u32> {
        fresh(stale, &one(held)).1.iter().map(|b| b.button).collect()
    }

    #[test]
    fn a_button_down_on_arrival_counts_only_once_released() {
        let mut stale = BTreeMap::new();
        assert_eq!(buttons(&mut stale, &[2]), [] as [u32; 0]);
        assert_eq!(buttons(&mut stale, &[2, 3]), [3]);
        assert_eq!(buttons(&mut stale, &[]), [] as [u32; 0]);
        assert_eq!(buttons(&mut stale, &[2]), [2]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn joystick_events() {
        let mut held = BTreeSet::new();
        system::apply(&mut held, [0, 0, 0, 0, 1, 0, 0x81, 4]);
        system::apply(&mut held, [0, 0, 0, 0, 0x01, 0x80, 2, 7]);
        assert_eq!(held, BTreeSet::from([4, HAT]));
        system::apply(&mut held, [0, 0, 0, 0, 0, 0, 1, 4]);
        system::apply(&mut held, [0, 0, 0, 0, 0, 0, 2, 7]);
        assert!(held.is_empty());
        assert_eq!([label(0), label(HAT), label((9 << 16) | 3)], ["Button 1", "D-pad up", "Button 3"]);
    }
}
