//! A tray icon that lives only while it is being used.
//!
//! The StatusNotifierItem protocol ties an icon to a D-Bus connection, so the
//! icon disappears with the process. This one leaves after one action, or when
//! nobody uses it. The applets in shell/ provide a permanent icon instead.

use crate::{headline, icon, next_verb, notify, run_helper};
use hidedgpu::status::{Status, Visibility, status};
use hidedgpu::sys::RealSys;
use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

const IDLE: Duration = Duration::from_secs(60);
/// How long the new state stays visible after an action.
const LINGER: Duration = Duration::from_secs(5);

enum Event {
    Toggle,
    Quit,
}

struct Icon {
    status: Status,
    busy: bool,
    events: Sender<Event>,
}

impl ksni::Tray for Icon {
    // Left click toggles where the desktop supports it, and the menu works everywhere.
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        "hidedgpu".into()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }
    fn title(&self) -> String {
        headline(&self.status)
    }
    fn icon_name(&self) -> String {
        icon(self.status.visibility).into()
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: headline(&self.status),
            description: if self.busy { "Working...".into() } else { self.status.detail.clone() },
            ..Default::default()
        }
    }
    fn activate(&mut self, _x: i32, _y: i32, _token: Option<String>) {
        let _ = self.events.send(Event::Toggle);
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let action = match (self.busy, self.status.visibility) {
            (true, _) => "Working...",
            (_, Visibility::Available) => "Hide GPU",
            _ => "Restore GPU",
        };
        vec![
            StandardItem { label: headline(&self.status), enabled: false, ..Default::default() }.into(),
            MenuItem::Separator,
            StandardItem {
                label: action.into(),
                enabled: !self.busy,
                activate: Box::new(|t: &mut Self, _| drop(t.events.send(Event::Toggle))),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Remove this icon".into(),
                activate: Box::new(|t: &mut Self, _| drop(t.events.send(Event::Quit))),
                ..Default::default()
            }
            .into(),
        ]
    }
}

pub fn run() -> ExitCode {
    let (events, inbox) = channel();
    let icon = Icon { status: status(&RealSys), busy: false, events };
    let handle = match icon.spawn() {
        Ok(h) => h,
        Err(e) => {
            eprintln!(
                "hidedgpu: this desktop has no tray for the icon ({e}). Use \"hidedgpu toggle\", or see \
                 \"Tray icon\" in the README."
            );
            return ExitCode::from(1);
        }
    };
    let mut code = 0;
    if let Ok(Event::Toggle) = inbox.recv_timeout(IDLE) {
        let verb = next_verb(status(&RealSys).visibility);
        handle.update(|i| i.busy = true);
        let outcome = run_helper(verb, &[], false);
        handle.update(|i| {
            i.busy = false;
            i.status = status(&RealSys);
        });
        notify(&outcome);
        code = outcome.code;
        std::thread::sleep(LINGER);
    }
    handle.shutdown().wait();
    ExitCode::from(code)
}
