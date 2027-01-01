//! The unprivileged half: shows the state, and asks polkit to run the helper.

#[cfg(feature = "tray")]
mod tray;

use hidedgpu::pci::Bdf;
use hidedgpu::status::{Status, Visibility, status};
use hidedgpu::sys::RealSys;
use std::io::{IsTerminal, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

/// Must match the path in the installed polkit policy.
const HELPER: &str = match option_env!("HIDEDGPU_HELPER") {
    Some(path) => path,
    None => "/usr/local/libexec/hidedgpu-helper",
};

const HELP: &str = "\
Hide an NVIDIA GPU from Linux, and bring it back, without rebooting.

Usage: hidedgpu [COMMAND] [OPTIONS]

Commands:
  status    Show whether the GPU is available or hidden (default)
  check     Say whether the GPU could be hidden now; changes nothing
  hide      Hide the GPU from applications; the desktop keeps it
  restore   Bring the GPU back
  toggle    Hide the GPU if it is available, restore it if it is not
  tray      Show a tray icon until you have used it, then exit

Options:
  --force             For hide and toggle: hide the GPU even if programs use it;
                      they keep it until they exit
  --remove            For check, hide and toggle: take the GPU off the PCI bus, so
                      that the desktop cannot use it either; see docs/remove.md
  --device <ADDRESS>  For check, hide and toggle: which GPU, as 0000:01:00.0
  --notify            For hide, restore and toggle: show a desktop notification
  --json              For status: one JSON object, also suitable for Waybar
  --genmon            For status: output for Xfce's Generic Monitor plugin
  -h, --help          Show this help
  -V, --version       Show the version

Exit status: 0 success, 1 usage or authorization problem, 2 refused and nothing
changed, 3 failed and rolled back, 4 the kernel is waiting, 5 failed, 6 programs
use the GPU and nothing changed.";

pub struct Outcome {
    pub code: u8,
    pub message: String,
}

/// In colour. Not every panel adapts symbolic icons to its own colour, which
/// makes them invisible on dark ones.
pub fn icon(v: Visibility) -> &'static str {
    match v {
        Visibility::Available => "hidedgpu-available",
        Visibility::Hidden | Visibility::Absent => "hidedgpu-hidden",
        Visibility::Degraded | Visibility::Stuck => "dialog-warning",
    }
}

pub fn headline(s: &Status) -> String {
    let state = match s.visibility {
        Visibility::Available => "available",
        Visibility::Hidden => "hidden",
        Visibility::Degraded => "not fully working",
        Visibility::Stuck => "waiting to be hidden",
        Visibility::Absent => "not found",
    };
    format!("{}: {state}", s.model)
}

/// What a click on "toggle" should do.
pub fn next_verb(v: Visibility) -> &'static str {
    if v == Visibility::Available { "hide" } else { "restore" }
}

/// Run the helper as root and wait for it.
pub fn run_helper(verb: &str, options: &[String], show_progress: bool) -> Outcome {
    let fail = |message: String| Outcome { code: 1, message };
    if !Path::new(HELPER).exists() {
        return fail(format!("{HELPER} is missing. Install hidedgpu first: {}", env!("CARGO_PKG_REPOSITORY")));
    }
    let is_root = std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0);
    let mut command = if is_root { Command::new(HELPER) } else { Command::new("pkexec") };
    if !is_root {
        command.arg(HELPER);
    }
    command.arg(verb).args(options).stdin(Stdio::null());
    if !show_progress {
        command.stderr(Stdio::null());
    } else {
        command.stderr(Stdio::inherit());
    }
    let output = match command.output() {
        Ok(o) => o,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return fail(format!("pkexec is not installed. Install polkit, or run: sudo hidedgpu {verb}"));
        }
        Err(e) => return fail(format!("Could not start the helper: {e}.")),
    };
    let message = String::from_utf8_lossy(&output.stdout).trim().to_string();
    match output.status.code() {
        Some(0) => Outcome { code: 0, message },
        // pkexec's own exit codes. The helper never uses them.
        Some(126) => fail("Cancelled. Nothing was changed.".into()),
        Some(127) => fail("Not authorized, or no polkit agent is running. Nothing was changed.".into()),
        Some(code @ 2..=6) if !message.is_empty() => Outcome { code: code as u8, message },
        _ => Outcome {
            code: 5,
            message: format!("The helper stopped unexpectedly ({}). Check \"hidedgpu status\".", output.status),
        },
    }
}

/// Best effort: a desktop without notify-send still gets the exit status.
pub fn notify(outcome: &Outcome) {
    let now = status(&RealSys);
    let _ = Command::new("notify-send")
        .args(["--app-name=NVIDIA GPU visibility", "--icon", icon(now.visibility), "--"])
        .args([&headline(&now), &outcome.message])
        .status();
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn show_status(format: &str) -> String {
    let s = status(&RealSys);
    let tooltip = format!("{}\n{}", headline(&s), s.detail);
    match format {
        "--json" => {
            let fields = [
                ("class", s.visibility.id()),
                // Waybar can show this instead of the long text.
                ("alt", s.visibility.id()),
                ("text", &headline(&s)),
                ("tooltip", &tooltip),
                ("model", &s.model),
                ("detail", &s.detail),
                // For the applets of Plasma and GNOME, which do adapt them.
                ("icon", &format!("{}-symbolic", icon(s.visibility))),
            ];
            let fields: Vec<String> =
                fields.iter().map(|(k, v)| format!("\"{k}\":{}", json_string(v))).collect();
            format!("{{{}}}", fields.join(","))
        }
        "--genmon" => format!(
            "<icon>{}</icon><iconclick>hidedgpu toggle --notify</iconclick><tool>{}</tool>",
            icon(s.visibility),
            xml(&tooltip)
        ),
        _ => {
            let address = s.gpu.as_ref().map(|g| format!(" ({g})")).unwrap_or_default();
            format!("{}{address}\n{}.", headline(&s), s.detail)
        }
    }
}

struct Args {
    command: String,
    /// Passed on to the helper.
    options: Vec<String>,
    notify: bool,
    format: String,
}

fn parse(args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args { command: String::new(), options: vec![], notify: false, format: String::new() };
    let mut args = args;
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" | "-V" | "--version" => parsed.command = a,
            "--notify" => parsed.notify = true,
            "--force" | "--remove" => parsed.options.push(a),
            "--json" | "--genmon" => parsed.format = a,
            "--device" => {
                let v = args.next().ok_or("--device needs a PCI address")?;
                let device = Bdf::parse(&v).ok_or(format!("\"{v}\" is not a PCI address"))?;
                parsed.options.push(device.to_string());
            }
            "status" | "check" | "hide" | "restore" | "toggle" | "tray" if parsed.command.is_empty() => {
                parsed.command = a
            }
            _ => return Err(format!("unexpected argument \"{a}\"")),
        }
    }
    if parsed.command.is_empty() {
        parsed.command = "status".into();
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("hidedgpu: {e}\nTry \"hidedgpu --help\".");
            return ExitCode::from(1);
        }
    };
    let mut out = std::io::stdout();
    let verb = match args.command.as_str() {
        "-h" | "--help" => {
            let _ = writeln!(out, "{HELP}");
            return ExitCode::SUCCESS;
        }
        "-V" | "--version" => {
            let _ = writeln!(out, "hidedgpu {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "status" => {
            let _ = writeln!(out, "{}", show_status(&args.format));
            return ExitCode::SUCCESS;
        }
        "tray" => {
            #[cfg(feature = "tray")]
            return tray::run();
            #[cfg(not(feature = "tray"))]
            {
                eprintln!("hidedgpu: built without the \"tray\" feature");
                return ExitCode::from(1);
            }
        }
        "toggle" => next_verb(status(&RealSys).visibility),
        other => other,
    };
    let options = if verb == "restore" { vec![] } else { args.options };
    // Applets read stderr for the reason of a failure, so keep progress out of it.
    let show_progress = !args.notify && std::io::stderr().is_terminal();
    let outcome = run_helper(verb, &options, show_progress);
    if args.notify {
        notify(&outcome);
    }
    if outcome.code == 0 {
        let _ = writeln!(out, "{}", outcome.message);
    } else {
        eprintln!("{}", outcome.message);
        if outcome.code == 6 && std::io::stderr().is_terminal() {
            eprintln!("To hide it anyway: hidedgpu hide --force");
        }
    }
    ExitCode::from(outcome.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Args, String> {
        parse(a.iter().map(|s| s.to_string()))
    }

    #[test]
    fn arguments() {
        assert_eq!(args(&[]).unwrap().command, "status");
        let a = args(&["toggle", "--notify", "--device", "0000:01:00.0"]).unwrap();
        assert!(a.notify && a.options == ["0000:01:00.0"]);
        assert!(args(&["hide", "restore"]).is_err());
        assert!(args(&["--device"]).is_err());
        assert!(args(&["--device", "../../etc"]).is_err());
    }

    #[test]
    fn json_is_escaped() {
        assert_eq!(json_string("a\"b\\c\nd"), r#""a\"b\\c\u000ad""#);
    }
}
