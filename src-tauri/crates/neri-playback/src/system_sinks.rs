//! System output sinks (PipeWire / PulseAudio) through the `pactl` CLI.
//!
//! On a desktop running a sound server, the server keeps the ALSA hardware of the
//! *active* card open exclusively. That card therefore never passes cpal's
//! "can this device be opened" probe, so the very device the user is listening to
//! is missing from the ALSA device list, while every idle card shows up. The layer
//! a desktop such as KDE actually switches between is the sink list, and `pactl`
//! is the CLI shipped with the client library - using it avoids a build-time
//! dependency on libpulse headers. When `pactl` is absent or no server answers,
//! callers fall back to the ALSA device list.
//!
//! The sink description is already composed and localized by the server
//! (`<card name> <profile description>`, e.g. `Example USB Audio 模拟立体声`), so it is
//! used as the display label as-is.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const PACTL: &str = "pactl";
/// A healthy server answers within milliseconds. A stuck one never does, and `pactl`
/// would wait with it, taking the device list and the unplug detection down as well.
const PACTL_TIMEOUT: Duration = Duration::from_secs(3);

pub struct SystemSink {
    /// Sink name used by the sound server, e.g. `alsa_output.usb-...analog-stereo`
    pub name: String,
    /// Human readable, already localized description reported by the server
    pub description: String,
    /// Whether this is the sink the server currently routes new streams to
    pub is_default: bool,
}

/// Runs `pactl` with a C locale so the field labels stay parseable.
///
/// Returns `None` when the binary is missing, the server does not answer or the
/// command fails, which callers treat as "no sound server, use ALSA".
fn pactl(args: &[&str]) -> Option<String> {
    // Inside an AppImage the bundled libraries would be loaded by the system `pactl` too.
    let mut command = neri_common::appimage::system_command(PACTL);
    command.args(args).env("LC_ALL", "C").env("LANG", "C");
    output_within(command, PACTL_TIMEOUT)
}

/// Standard output of a successful command, or `None` when it fails or is still
/// running after `limit`, in which case it is killed.
fn output_within(mut command: Command, limit: Duration) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on another thread: a sink list larger than the pipe buffer blocks the
    // child until somebody drains it, and a read cannot be given a deadline.
    let (sender, receiver) = mpsc::channel();
    let reader = thread::Builder::new()
        .name("pactl-output".into())
        .spawn(move || {
            let mut text = String::new();
            let read = stdout.read_to_string(&mut text);
            let _ = sender.send(read.map(|_| text));
        });
    let output = match reader {
        Ok(_) => receiver.recv_timeout(limit).ok(),
        Err(_) => None,
    };
    if output.is_none() {
        log::warn!(target: "system-sinks", "sound server did not answer within {limit:?}");
        let _ = child.kill();
    }
    let succeeded = child.wait().is_ok_and(|status| status.success());
    output?.ok().filter(|_| succeeded)
}

/// Extracts `(name, description)` pairs from `pactl list sinks` output.
///
/// Every sink is a `Sink #<id>` header followed by tab-indented fields; property
/// list entries are indented twice and are skipped, so `Name:` and `Description:`
/// can only match a field of the current sink.
fn parse_sinks(text: &str) -> Vec<(String, String)> {
    let mut sinks = Vec::new();
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    for line in text.lines() {
        let Some(field) = line.strip_prefix('\t') else {
            // A non-indented line is the next `Sink #<id>` header, so flush.
            if let (Some(name), Some(description)) = (name.take(), description.take()) {
                sinks.push((name, description));
            }
            continue;
        };
        if field.starts_with('\t') {
            continue;
        }
        if let Some(value) = field.strip_prefix("Name: ") {
            name = Some(value.trim().to_string());
        } else if let Some(value) = field.strip_prefix("Description: ") {
            description = Some(value.trim().to_string());
        }
    }
    if let (Some(name), Some(description)) = (name, description) {
        sinks.push((name, description));
    }
    sinks
}

/// Lists the sound server sinks, or `None` when there is no usable server.
pub fn list() -> Option<Vec<SystemSink>> {
    let sinks = parse_sinks(&pactl(&["list", "sinks"])?);
    if sinks.is_empty() {
        return None;
    }
    let default = default_sink();
    Some(
        sinks
            .into_iter()
            .map(|(name, description)| SystemSink {
                is_default: default.as_deref() == Some(name.as_str()),
                name,
                description,
            })
            .collect(),
    )
}

/// The sink the server currently routes new streams to, or `None` without a usable server.
pub fn default_sink() -> Option<String> {
    pactl(&["get-default-sink"])
        .map(|text| text.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// Sink names only, from the much lighter `pactl list short sinks`.
pub fn sink_names() -> Option<Vec<String>> {
    Some(parse_short_sink_names(&pactl(&["list", "short", "sinks"])?))
}

/// `pactl list short sinks` prints one tab-separated row per sink: `<id>\t<name>\t<driver>\t...`
fn parse_short_sink_names(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split('\t').nth(1))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// Routes new streams to `sink` by making it the server default.
///
/// Playback keeps using the default ALSA PCM, which the sound server maps to its
/// default sink, so the caller only has to reopen that stream afterwards.
pub fn set_default(sink: &str) -> Result<(), String> {
    let known = list().is_some_and(|sinks| sinks.iter().any(|candidate| candidate.name == sink));
    if !known {
        return Err(format!("unknown system output sink: {sink}"));
    }
    match pactl(&["set-default-sink", sink]) {
        Some(_) => Ok(()),
        None => Err(format!("could not set system output sink to {sink}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_stuck_command_is_given_up() {
        let started = Instant::now();
        let output = output_within(shell("exec sleep 60"), Duration::from_millis(100));
        assert_eq!(output, None);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn output_larger_than_the_pipe_buffer_is_read_completely() {
        let limit = Duration::from_secs(30);
        let script = "i=0; while [ $i -lt 4000 ]; do echo 0123456789012345678901234567890123456789; i=$((i+1)); done";
        assert_eq!(
            output_within(shell(script), limit).map(|text| text.len()),
            Some(4000 * 41),
        );
        assert_eq!(output_within(shell("echo partial; exit 1"), limit), None);
    }

    #[test]
    fn parses_short_sink_rows() {
        let text = "53\talsa_output.usb-Example.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tRUNNING\n\
                    61\tbluez_output.00_11_22_33_44_55.1\tPipeWire\ts16le 2ch 48000Hz\tSUSPENDED\n\n";
        assert_eq!(
            parse_short_sink_names(text),
            vec![
                "alsa_output.usb-Example.analog-stereo".to_string(),
                "bluez_output.00_11_22_33_44_55.1".to_string(),
            ],
        );
    }

    #[test]
    fn parses_name_and_description_per_sink() {
        let text = "Sink #53\n\tState: RUNNING\n\tName: alsa_output.usb-Example.analog-stereo\n\
                    \tDescription: Example USB Audio 模拟立体声\n\tDriver: PipeWire\n\tProperties:\n\
                    \t\talsa.card_name = \"Example USB Audio\"\n\t\tdevice.description = \"Example USB Audio\"\n\
                    Sink #57\n\tState: SUSPENDED\n\tName: alsa_output.usb-Example2.analog-stereo\n\
                    \tDescription: Example Surround Audio 模拟立体声\n";
        assert_eq!(
            parse_sinks(text),
            vec![
                (
                    "alsa_output.usb-Example.analog-stereo".to_string(),
                    "Example USB Audio 模拟立体声".to_string()
                ),
                (
                    "alsa_output.usb-Example2.analog-stereo".to_string(),
                    "Example Surround Audio 模拟立体声".to_string()
                ),
            ],
        );
    }

    #[test]
    fn ignores_property_lines_that_look_like_fields() {
        // `node.name` / `api.alsa.name` must not be mistaken for the sink name
        let text = "Sink #1\n\tName: real-sink\n\tDescription: Real sink\n\tProperties:\n\
                    \t\tnode.name = \"node-name\"\n\t\tapi.alsa.name = \"USB Audio\"\n";
        assert_eq!(
            parse_sinks(text),
            vec![("real-sink".to_string(), "Real sink".to_string())]
        );
    }

    #[test]
    fn skips_incomplete_blocks() {
        let text = "Sink #1\n\tName: only-name\nSink #2\n\tState: IDLE\n";
        assert!(parse_sinks(text).is_empty());
    }
}
