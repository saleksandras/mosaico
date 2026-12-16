//! Bluetooth SIG Heart Rate Service. One receiver, owned by the LVGL task.
mod nimble;
mod transport;
mod ui;
pub(super) use ui::HeartRateScreen;

use alloc::{format, string::String, vec::Vec};

const HEART_RATE: u16 = 0x180d;
// Bluetooth Base UUID with the Heart Rate Service ID, in advertising byte order.
const HEART_RATE_LONG: [u8; 16] = 0x0000180d_0000_1000_8000_00805f9b34fb_u128.to_le_bytes();
const MEASUREMENT: u16 = 0x2a37;
const CCCD: u16 = 0x2902;
const STALE_MS: i64 = 5_000;
const SETUP_RETRIES: u8 = 2;
const SETUP_SECONDS: i64 = 30;
const GATT_IDLE_SECONDS: i64 = 5;
const LINK_FAILED: i32 = 0x23e; // BLE_HS_HCI_ERR(BLE_ERR_CONN_ESTABLISHMENT)

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
struct Address {
    kind: u8,
    bytes: [u8; 6],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sensor {
    address: Address,
    name: [u8; 29],
    signal: Option<i8>,
}

impl Sensor {
    fn title(&self) -> &str {
        let name = core::str::from_utf8(&self.name)
            .unwrap_or("")
            .trim_matches('\0')
            .trim();
        if name.is_empty() {
            "Heart rate sensor"
        } else {
            name
        }
    }

    fn id(&self) -> String {
        let [lo, hi, ..] = self.address.bytes;
        format!("Bluetooth LE  •  {hi:02X}:{lo:02X}")
    }

    fn is_forerunner(&self) -> bool {
        // The 955 may advertise only "Forerunner", without a model number.
        self.title()
            .split_ascii_whitespace()
            .any(|word| word.eq_ignore_ascii_case("Forerunner"))
    }
}

// Active scanning can deliver the local name and service list in separate packets.
fn advertisement(mut data: &[u8], address: Address) -> Option<(Sensor, bool)> {
    let mut sensor = Sensor {
        address,
        ..Sensor::default()
    };
    let mut hr = false;
    while let Some((&len, rest)) = data.split_first() {
        let Some((field, remaining)) = rest.split_at_checked(len.into()) else {
            break;
        };
        let Some((&kind, value)) = field.split_first() else {
            break;
        };
        data = remaining;
        match kind {
            0x02 | 0x03 => {
                hr |= value
                    .chunks_exact(2)
                    .any(|id| id == HEART_RATE.to_le_bytes())
            }
            0x06 | 0x07 => hr |= value.chunks_exact(16).any(|id| id == HEART_RATE_LONG),
            0x16 => hr |= value.starts_with(&HEART_RATE.to_le_bytes()),
            0x21 => hr |= value.starts_with(&HEART_RATE_LONG),
            0x08 | 0x09 if value.len() <= sensor.name.len() => {
                if let Ok(name) = core::str::from_utf8(value) {
                    // Keep user-visible device names on one line.
                    if !name.contains(char::is_control) {
                        sensor.name.fill(0);
                        sensor.name[..value.len()].copy_from_slice(value);
                    }
                }
            }
            _ => {}
        }
    }
    (hr || sensor.name[0] != 0).then_some((sensor, hr))
}

#[derive(Default)]
struct Scan {
    sensors: Vec<Sensor>,
    names: Vec<Sensor>,
}

impl Scan {
    // Stable ordering keeps a row under the user's finger as new devices appear.
    fn observe(&mut self, mut sensor: Sensor, hr: bool) -> Option<usize> {
        if let Some(i) = self
            .sensors
            .iter()
            .position(|s| s.address == sensor.address)
        {
            sensor.signal = sensor.signal.or(self.sensors[i].signal);
            self.sensors[i].signal = sensor.signal;
            if sensor.name[0] != 0 && self.sensors[i].name != sensor.name {
                self.sensors[i] = sensor;
                return Some(i);
            }
            return None;
        }
        if !hr {
            // Active scans repeat. One chatty device must not evict the other names
            // before their service lists arrive.
            if let Some(named) = self.names.iter_mut().find(|s| s.address == sensor.address) {
                *named = sensor;
                return None;
            }
            if self.names.len() == 32 {
                self.names.remove(0);
            }
            self.names.push(sensor);
            return None;
        }
        if self.sensors.len() == 16 {
            return None;
        }
        if sensor.name[0] == 0
            && let Some(named) = self
                .names
                .iter()
                .rev()
                .find(|s| s.address == sensor.address)
        {
            sensor.name = named.name;
        }
        self.sensors.push(sensor);
        Some(self.sensors.len() - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reading {
    Waiting,
    NoContact,
    Bpm(u16),
}

// Only the flags and heart rate are needed. Energy and RR intervals follow them.
fn measurement(data: &[u8]) -> Option<Reading> {
    let (&flags, value) = data.split_first()?;
    let bpm = if flags & 1 != 0 {
        u16::from_le_bytes([*value.first()?, *value.get(1)?])
    } else {
        u16::from(*value.first()?)
    };
    Some(if flags & 0x06 == 0x04 {
        Reading::NoContact
    } else if bpm == 0 {
        Reading::Waiting
    } else {
        Reading::Bpm(bpm)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Found(Sensor, bool),
    ScanDone,
    Connected {
        handle: u16,
        at_ms: i64,
        params: Option<nimble::LinkParams>,
    },
    Timing {
        handle: u16,
        at_ms: i64,
        update: TimingUpdate,
    },
    GapFailure {
        code: i32,
        // Only DISCONNECT carries the last link parameters, in 10 ms units.
        disconnect_timeout: Option<u16>,
        at_ms: i64,
    },
    Service(u16, u16),
    Characteristic {
        definition: u16,
        value: u16,
        measurement: bool,
    },
    Descriptor(u16),
    Done,
    Failed(i32),
    Sample(u16, Reading, i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Idle,
    Starting,
    Scanning,
    Pick,
    PausingWifi,
    Connecting,
    Service,
    Characteristics,
    Descriptors,
    Subscribing,
    Receiving,
    Retrying(Problem),
    Failed(Problem),
    Error(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    Ble(i32),
    SetupLimit,
    NoReading,
    Stalled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Problem {
    step: &'static str,
    cause: Cause,
    link_ms: Option<i64>,
}

impl core::fmt::Display for Problem {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}  •  ", self.step)?;
        match self.cause {
            Cause::Ble(code) if let Some(ms) = self.link_ms => {
                write!(f, "0x{code:03X}  •  {ms} ms")
            }
            Cause::Ble(code) => write!(f, "BLE 0x{code:03X}"),
            Cause::SetupLimit | Cause::NoReading => write!(f, "{SETUP_SECONDS} s limit"),
            Cause::Stalled => write!(f, "Stalled {GATT_IDLE_SECONDS} s"),
        }
    }
}

impl Problem {
    fn new(stage: Stage, cause: Cause, received: bool) -> Self {
        let step = match stage {
            Stage::Service => "Service discovery",
            Stage::Characteristics => "Finding heart rate",
            Stage::Descriptors => "Finding notifications",
            Stage::Subscribing => "Enabling notifications",
            Stage::Receiving if received => "Streaming",
            Stage::Receiving => "First reading",
            _ => "Connecting",
        };
        Self {
            step,
            cause,
            link_ms: None,
        }
    }

    fn gap(stage: Stage, code: i32, received: bool, disconnected: bool, elapsed_ms: i64) -> Self {
        let mut problem = Self::new(stage, Cause::Ble(code), received);
        if stage == Stage::Connecting {
            // A host can report a DISCONNECT before it finishes announcing
            // a new connection. Preserve that distinction from a failed CONNECT.
            problem.step = if disconnected {
                "Early drop"
            } else {
                "No link"
            };
            problem.link_ms = Some(elapsed_ms);
        }
        problem
    }

    fn needs_security(self) -> bool {
        // Host, ATT (0x100) and HCI (0x200) status ranges in ESP-IDF NimBLE.
        matches!(
            self.cause,
            Cause::Ble(23..=26 | 0x105 | 0x108 | 0x10c | 0x10f | 0x205 | 0x206)
        )
    }

    fn bluetooth_timeout(self) -> bool {
        // Host timeout, HCI connection timeout, or LL response timeout.
        matches!(self.cause, Cause::Ble(13 | 0x208 | 0x222))
    }

    fn setup_outcome(self, retries: u8) -> Stage {
        if retries < SETUP_RETRIES && !self.needs_security() {
            Stage::Retrying(self)
        } else {
            Stage::Failed(self)
        }
    }

    fn link_failed(self) -> bool {
        self.bluetooth_timeout()
            || matches!(
                self.cause,
                Cause::Ble(LINK_FAILED) | Cause::SetupLimit | Cause::NoReading | Cause::Stalled
            )
    }

    fn message(self) -> &'static str {
        let code = match self.cause {
            Cause::Stalled => return "Sensor setup stalled",
            Cause::NoReading => return "No heart rate received",
            Cause::SetupLimit => return "Sensor setup timed out",
            Cause::Ble(code) => code,
        };
        match code {
            _ if self.needs_security() => "Sensor access denied",
            _ if self.bluetooth_timeout() => "Bluetooth timed out",
            0x20d | 0x214 => "Sensor busy",
            0x213 | 0x215 => "Sensor ended the connection",
            LINK_FAILED => "Could not establish a link",
            7 | 0x216 => "Connection lost",
            _ => "Heart rate unavailable",
        }
    }

    fn details(self, earlier: &[Option<Self>]) -> String {
        use core::fmt::Write;
        if earlier.iter().all(Option::is_none) {
            return format!("{self}");
        }
        let mut text = String::new();
        for (i, p) in earlier
            .iter()
            .flatten()
            .chain(core::iter::once(&self))
            .enumerate()
        {
            if i > 0 {
                text.push('\n');
            }
            let _ = write!(text, "Attempt {}  •  {p}", i + 1);
        }
        text
    }
}

// Only stop the station for an explicit test. Leave its configuration intact
// and pair the stop with a restart on failure, rescan, or navigation.
unsafe extern "C" {
    fn wifi_station_is_connected() -> bool;
    fn esp_wifi_stop() -> i32;
    fn esp_wifi_start() -> i32;
    fn esp_wifi_connect() -> i32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WifiTrial {
    Off,
    Paused,
    Finished,
    RestoreFailed,
}

#[derive(Default)]
struct Handles {
    start: u16,
    end: u16,
    value: u16,
    cccd: u16,
}

impl Handles {
    // A CCCD may be separated from the value by other descriptors. Never use
    // the one belonging to the next characteristic in the same service.
    fn characteristic(&mut self, definition: u16, value: u16, measurement: bool) {
        if self.value != 0 && definition > self.value {
            self.end = self.end.min(definition - 1);
        } else if measurement {
            self.value = value;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamDrop {
    number: u32,
    code: i32,
    elapsed_seconds: i64,
    timeout_ms: u32,
    last_update: Option<TimingRecord>,
}

impl core::fmt::Display for StreamDrop {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "Last drop #{}  •  0x{:03X} after {} s",
            self.number, self.code, self.elapsed_seconds
        )?;
        if self.timeout_ms != 0 {
            write!(f, "  •  Timeout {} ms", self.timeout_ms)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimingUpdate {
    Request {
        timeout_ms: u32,
        declined: bool,
    },
    Result {
        status: i32,
        params: Option<nimble::LinkParams>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TimingRecord {
    update: TimingUpdate,
    seconds: i64,
}

impl core::fmt::Display for TimingRecord {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.update {
            TimingUpdate::Request { declined: true, .. } => write!(f, "Timing request declined")?,
            TimingUpdate::Request { .. } => write!(f, "Timing requested")?,
            TimingUpdate::Result { status: 0, .. } => write!(f, "Timing update applied")?,
            TimingUpdate::Result { status, .. } => {
                write!(f, "Timing update failed (0x{status:03X})")?
            }
        }
        write!(f, " at {} s", self.seconds)
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct LinkTiming {
    active: Option<nimble::LinkParams>,
    requested_ms: Option<u32>,
    last_update: Option<TimingRecord>,
}

impl LinkTiming {
    fn record(&mut self, update: TimingUpdate, elapsed_ms: i64) {
        match update {
            TimingUpdate::Request { timeout_ms, .. } => self.requested_ms = Some(timeout_ms),
            TimingUpdate::Result {
                params: Some(params),
                ..
            } => self.active = Some(params),
            TimingUpdate::Result { params: None, .. } => {}
        }
        self.last_update = Some(TimingRecord {
            update,
            seconds: elapsed_ms.max(0) / 1000,
        });
    }
}

// Receiver and sample timestamps use monotonic milliseconds, including the
// sub-second reconnect window. Convert to seconds only for display.
struct Receiver {
    generation: usize,
    stage: Stage,
    since: i64,
    deadline: i64,
    scan: Scan,
    selected: Option<Sensor>,
    link_started_ms: i64,
    timing: LinkTiming,
    profile: nimble::Profile,
    working_params: Option<nimble::LinkParams>,
    last_drop: Option<StreamDrop>,
    channels: nimble::Channels,
    connection: Option<u16>,
    enumerate_services: bool,
    handles: Handles,
    last: Option<(Reading, i64)>,
    first_bpm_at: Option<i64>,
    retries: u8,
    failures: [Option<Problem>; SETUP_RETRIES as usize],
    pending_error: Option<Problem>,
    wifi: WifiTrial,
}

impl Receiver {
    fn new() -> Self {
        Self {
            generation: 0,
            stage: Stage::Idle,
            since: 0,
            deadline: 0,
            scan: Scan::default(),
            selected: None,
            link_started_ms: 0,
            timing: LinkTiming::default(),
            profile: nimble::Profile::Standard,
            working_params: None,
            last_drop: None,
            channels: nimble::Channels::Auto,
            connection: None,
            enumerate_services: false,
            handles: Handles::default(),
            last: None,
            first_bpm_at: None,
            retries: 0,
            failures: [None; SETUP_RETRIES as usize],
            pending_error: None,
            wifi: WifiTrial::Off,
        }
    }

    fn stop(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        nimble::cancel(self);
        self.connection = None;
        self.timing = LinkTiming::default();
        self.stage = Stage::Idle;
        self.handles = Handles::default();
        self.last = None;
        self.first_bpm_at = None;
        self.pending_error = None;
    }

    fn search(&mut self, now: i64) {
        self.stop();
        self.resume_wifi();
        self.wifi = WifiTrial::Off;
        self.scan = Scan::default();
        self.selected = None;
        self.profile = nimble::Profile::Standard;
        self.working_params = None;
        self.last_drop = None;
        self.since = now;
        self.stage = Stage::Starting;
        transport::start();
    }

    fn choose(&mut self, sensor: Sensor, now: i64) {
        self.stop();
        self.selected = Some(sensor);
        self.profile = nimble::Profile::Standard;
        self.working_params = None;
        self.last_drop = None;
        self.reset_attempts(now);
        self.connect(now);
    }

    fn reset_attempts(&mut self, now: i64) {
        self.deadline = now + SETUP_SECONDS * 1000;
        self.enumerate_services = false;
        self.retries = 0;
        self.failures.fill(None);
    }

    fn can_pause_wifi(&self) -> bool {
        matches!(self.stage, Stage::Failed(p) if p.link_failed())
            && self.wifi == WifiTrial::Off
            && self.selected.is_some()
            && unsafe { wifi_station_is_connected() }
    }

    fn retry_without_wifi(&mut self, now: i64) {
        if !self.can_pause_wifi() {
            return;
        }
        if unsafe { esp_wifi_stop() } != 0 {
            self.fail("Could not stop Wi-Fi");
            return;
        }
        self.wifi = WifiTrial::Paused;
        self.since = now;
        self.stage = Stage::PausingWifi;
    }

    fn resume_wifi(&mut self) {
        if self.wifi == WifiTrial::Paused {
            self.wifi = if unsafe { esp_wifi_start() == 0 && esp_wifi_connect() == 0 } {
                WifiTrial::Finished
            } else {
                WifiTrial::RestoreFailed
            };
        }
    }

    fn retry_due(&self, now: i64) -> bool {
        now - self.since >= i64::from(self.retries) * 500
    }

    fn connect(&mut self, now: i64) {
        let Some(sensor) = self.selected else {
            self.fail("Choose a sensor. Scan again.");
            return;
        };
        // stop() retired the picker or previous link. Initiating already
        // listens for this address, including its public/random address type.
        self.stage = Stage::Connecting;
        self.link_started_ms = now;
        let policy = self.update_policy();
        let rc = nimble::connect(
            self.generation,
            &sensor.address,
            &mut self.channels,
            self.profile,
            self.working_params,
            policy,
        );
        if rc != 0 {
            self.pending_error = Some(Problem::new(
                self.stage,
                Cause::Ble(rc),
                self.first_bpm_at.is_some(),
            ));
        }
    }

    fn update_policy(&self) -> nimble::UpdatePolicy {
        use nimble::UpdatePolicy::*;
        let forerunner = self.selected.as_ref().is_some_and(Sensor::is_forerunner);
        if let Some(drop) = self.last_drop {
            // A second recovery attempt always allows normal negotiation.
            return if self.retries != 1 || drop.code != 0x208 {
                SensorTiming
            } else if forerunner {
                KeepInitial
            } else if (1..nimble::SUPERVISION_MS).contains(&drop.timeout_ms) {
                MinimumTimeout
            } else {
                SensorTiming
            };
        }
        // A 0x23E establishment failure never got to negotiate parameters.
        // If setup failed on an open link, allow the sensor's settings next.
        if forerunner && self.link_failures() == usize::from(self.retries) {
            KeepInitial
        } else {
            SensorTiming
        }
    }

    fn link_failures(&self) -> usize {
        self.failures
            .iter()
            .flatten()
            .filter(|p| p.cause == Cause::Ble(LINK_FAILED))
            .count()
    }

    fn fail(&mut self, message: &'static str) {
        self.stop();
        self.stage = Stage::Error(message);
    }

    fn tick(&mut self, now: i64) {
        // NimBLE finishes outstanding GATT procedures with ENOTCONN before
        // sending the actual GAP disconnect reason. Drain both before retrying.
        if let Some(problem) = self.pending_error.take() {
            self.connection_failed(problem, now);
            return;
        }
        match self.stage {
            Stage::Starting if nimble::ready() => {
                if nimble::scan(self.generation) == 0 {
                    self.since = now;
                    self.stage = Stage::Scanning;
                } else {
                    self.fail("Could not scan. Try again.");
                }
            }
            Stage::Starting if now - self.since >= 8_000 || transport::unavailable() => {
                self.fail("Bluetooth unavailable. Try again.");
            }
            Stage::PausingWifi if !unsafe { wifi_station_is_connected() } => {
                if let Some(sensor) = self.selected {
                    self.choose(sensor, now);
                }
            }
            Stage::PausingWifi if now - self.since >= 3_000 => self.fail("Could not stop Wi-Fi"),
            Stage::Retrying(problem) if now >= self.deadline => self.stage = Stage::Failed(problem),
            Stage::Retrying(problem) if self.retry_due(now) && nimble::ready() => {
                self.failures[usize::from(self.retries - 1)] = Some(problem);
                self.connect(now);
            }
            _ => {
                if let Some(cause) = self.setup_timeout(now) {
                    self.connection_failed(
                        Problem::new(self.stage, cause, self.first_bpm_at.is_some()),
                        now,
                    );
                }
            }
        }
    }

    fn setup_timeout(&self, now: i64) -> Option<Cause> {
        let discovering = matches!(
            self.stage,
            Stage::Service | Stage::Characteristics | Stage::Descriptors | Stage::Subscribing
        );
        // Any valid HR packet completes setup, including zero or no contact.
        // A stale display alone never ends an established stream.
        let pending = discovering || self.stage == Stage::Connecting;
        if self.stage == Stage::Receiving && self.last.is_none() && now >= self.deadline {
            Some(Cause::NoReading)
        } else if pending && now >= self.deadline {
            Some(Cause::SetupLimit)
        } else if discovering && now - self.since >= GATT_IDLE_SECONDS * 1000 {
            Some(Cause::Stalled)
        } else {
            None
        }
    }

    fn after_failure(&mut self, problem: Problem, now: i64) -> Stage {
        if self.first_bpm_at.is_some() {
            // A stream can outlive the initial setup deadline by hours. Only
            // a new live reading earns a fresh retry window. Never reconnect
            // to a sensor that deliberately ended an established stream.
            if !problem.bluetooth_timeout() || self.selected.is_none() {
                return Stage::Failed(problem);
            }
            // A 955 can send several readings before timing out. Don't lock
            // its next connection to that interval, latency or channel mode.
            if self.selected.as_ref().is_some_and(Sensor::is_forerunner) {
                self.working_params = None;
                self.profile = nimble::Profile::Standard;
            }
            self.reset_attempts(now);
        } else {
            // If the saved settings didn't reconnect, return to a range of
            // intervals. Only rotate profiles on failed link establishment.
            self.working_params = None;
            if problem.cause == Cause::Ble(LINK_FAILED) {
                self.profile = self.profile.next();
            }
        }
        // A failed link tells us nothing about the sensor's support for a
        // service UUID lookup. Only change queries after discovery itself fails.
        if self.stage == Stage::Service && problem.cause != Cause::Ble(LINK_FAILED) {
            self.enumerate_services = true;
        }
        if now + 1_000 >= self.deadline {
            Stage::Failed(problem)
        } else {
            problem.setup_outcome(self.retries)
        }
    }

    fn connection_failed(&mut self, problem: Problem, now: i64) {
        let next = self.after_failure(problem, now);
        self.stop();
        if matches!(next, Stage::Retrying(_)) {
            self.retries += 1;
            self.since = now;
        }
        self.stage = next;
    }

    fn event(&mut self, generation: usize, event: Event, now: i64) -> Option<usize> {
        use Stage::*;
        if generation != self.generation {
            // Connection completion can race a swipe away or a rescan.
            if let Event::Connected { handle, .. } = event {
                nimble::disconnect(handle);
            }
            return None;
        }
        if let Event::GapFailure {
            code,
            disconnect_timeout,
            at_ms,
        } = event
        {
            let elapsed_ms = (at_ms - self.link_started_ms).max(0);
            // Keep the last live drop visible across automatic recovery, even
            // if a subsequent connection attempt fails before reaching GATT.
            if self.first_bpm_at.is_some()
                && self.connection.is_some()
                && let Some(timeout) = disconnect_timeout
            {
                self.last_drop = Some(StreamDrop {
                    number: self
                        .last_drop
                        .map_or(1, |drop| drop.number.saturating_add(1)),
                    code,
                    elapsed_seconds: elapsed_ms / 1000,
                    timeout_ms: u32::from(timeout) * 10,
                    last_update: self.timing.last_update,
                });
            }
            self.connection = None;
            self.pending_error = Some(Problem::gap(
                self.stage,
                code,
                self.first_bpm_at.is_some(),
                disconnect_timeout.is_some(),
                elapsed_ms,
            ));
            return None;
        }
        if self.pending_error.is_some() {
            return None;
        }
        let rc = match (self.stage, event) {
            (Scanning, Event::Found(sensor, hr)) => return self.scan.observe(sensor, hr),
            (Scanning, Event::ScanDone) => {
                self.stage = Pick;
                0
            }
            (
                Connecting,
                Event::Connected {
                    handle,
                    at_ms,
                    params,
                },
            ) => {
                self.link_started_ms = at_ms;
                self.connection = Some(handle);
                self.timing.active = params;
                self.stage = Service;
                self.since = now;
                nimble::find_service(generation, handle, self.enumerate_services)
            }
            (
                _,
                Event::Timing {
                    handle,
                    at_ms,
                    update,
                },
            ) if self.connection == Some(handle) => {
                self.timing.record(update, at_ms - self.link_started_ms);
                0
            }
            (Service, Event::Service(start, end)) => {
                self.handles.start = start;
                self.handles.end = end;
                self.next_step(now)
            }
            (
                Characteristics,
                Event::Characteristic {
                    definition,
                    value,
                    measurement,
                },
            ) => {
                self.handles.characteristic(definition, value, measurement);
                self.since = now;
                0
            }
            (Descriptors, Event::Descriptor(handle)) => {
                self.handles.cccd = handle;
                self.next_step(now)
            }
            (Subscribing, Event::Done) => {
                self.stage = Receiving;
                self.since = now;
                0
            }
            (_, Event::Done) => self.next_step(now),
            (Receiving | Subscribing, Event::Sample(handle, reading, at))
                if handle == self.handles.value =>
            {
                // A sensor can send zero or no-contact packets while waking up.
                if matches!(reading, Reading::Bpm(_)) {
                    self.first_bpm_at.get_or_insert(at);
                    if matches!(self.channels, nimble::Channels::Rejected(_)) {
                        self.profile = nimble::Profile::Standard;
                    }
                    // A request alone doesn't prove a link worked. Save the
                    // controller's actual settings only after receiving BPM.
                    self.working_params = self.timing.active;
                    self.failures.fill(None);
                }
                self.last = Some((reading, at));
                0
            }
            (_, Event::Failed(code)) => code,
            _ => 0,
        };
        if rc != 0 {
            self.pending_error = Some(Problem::new(
                self.stage,
                Cause::Ble(rc),
                self.first_bpm_at.is_some(),
            ));
        }
        None
    }

    fn next_step(&mut self, now: i64) -> i32 {
        let Some(conn) = self.connection else {
            return 7; // BLE_HS_ENOTCONN
        };
        let h = &self.handles;
        let id = self.generation;
        self.since = now;
        match self.stage {
            Stage::Service if h.start != 0 && h.end > h.start => {
                self.stage = Stage::Characteristics;
                nimble::characteristics(id, conn, h.start, h.end)
            }
            Stage::Service if h.start == 0 && !self.enumerate_services => {
                // An empty targeted result completed normally. We can try
                // Read By Group Type on the same link without reconnecting.
                self.enumerate_services = true;
                nimble::find_service(id, conn, true)
            }
            Stage::Characteristics if h.value != 0 && h.value < h.end => {
                self.stage = Stage::Descriptors;
                nimble::descriptors(id, conn, h.value, h.end)
            }
            Stage::Descriptors if h.cccd > h.value && h.cccd <= h.end => {
                self.stage = Stage::Subscribing;
                nimble::subscribe(id, conn, h.cccd)
            }
            _ => {
                self.fail(match self.stage {
                    Stage::Service => "Heart rate service missing",
                    Stage::Characteristics => "No heart rate measurement",
                    _ => "Notifications unavailable",
                });
                0
            }
        }
    }

    fn reading(&self, now: i64) -> Option<Reading> {
        self.last
            .filter(|(_, at)| now - at < STALE_MS)
            .map(|(r, _)| r)
    }

    // Advance only with measurements, even when consecutive BPM values match.
    // A silent sensor must never look live just because the UI timer ticks.
    fn stream_seconds(&self) -> i64 {
        match (self.first_bpm_at, self.last) {
            (Some(first), Some((Reading::Bpm(_), latest))) => (latest - first).max(0) / 1000,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nimble::UpdatePolicy::*;

    #[test]
    fn early_disconnect_and_failed_connect_keep_separate_timing() {
        let failed = Problem::gap(Stage::Connecting, LINK_FAILED, false, false, 418);
        let dropped = Problem::gap(Stage::Connecting, LINK_FAILED, false, true, 375);
        assert_eq!(failed.details(&[]), "No link  •  0x23E  •  418 ms");
        assert_eq!(dropped.details(&[]), "Early drop  •  0x23E  •  375 ms");
        assert_eq!(dropped.setup_outcome(1), Stage::Retrying(dropped));
        let service = Problem::gap(Stage::Service, 0x208, false, true, 6200);
        assert_eq!(service.details(&[]), "Service discovery  •  BLE 0x208");
        assert!(
            dropped
                .details(&[Some(failed)])
                .contains("Attempt 2  •  Early drop")
        );
    }

    #[test]
    fn link_recovery_only_counts_establishment_failures() {
        let mut rx = Receiver::new();
        let link = Problem::new(Stage::Connecting, Cause::Ble(LINK_FAILED), false);
        let discovery = Problem::new(Stage::Service, Cause::Stalled, false);
        rx.failures = [Some(link), Some(discovery)];
        assert_eq!(rx.link_failures(), 1);
        rx.failures = [Some(link), Some(link)];
        assert_eq!(rx.link_failures(), 2);
    }

    #[test]
    fn stalled_discovery_leaves_time_for_a_fresh_connection() {
        let mut rx = Receiver::new();
        rx.deadline = 30_000;
        rx.since = 8_000;
        for stage in [
            Stage::Service,
            Stage::Characteristics,
            Stage::Descriptors,
            Stage::Subscribing,
        ] {
            rx.stage = stage;
            assert_eq!(rx.setup_timeout(12_000), None);
            assert_eq!(rx.setup_timeout(13_000), Some(Cause::Stalled));
            assert_eq!(rx.setup_timeout(30_000), Some(Cause::SetupLimit));
        }
        rx.stage = Stage::Connecting;
        assert_eq!(rx.setup_timeout(13_000), None);
        assert_eq!(rx.setup_timeout(30_000), Some(Cause::SetupLimit));
        rx.stage = Stage::Receiving;
        assert_eq!(rx.setup_timeout(29_000), None);
        assert_eq!(rx.setup_timeout(30_000), Some(Cause::NoReading));
        rx.last = Some((Reading::NoContact, 14_000));
        assert_eq!(rx.setup_timeout(30_000), None);
    }

    #[test]
    fn forerunner_prefers_six_seconds_on_the_initial_link() {
        let mut rx = Receiver::new();
        for (name, protect) in [
            ("Forerunner", true),
            ("Garmin Forerunner 955", true),
            ("forerunner 955 Solar", true),
            ("Garmin", false),
            ("HR Test", false),
            ("", false),
        ] {
            let mut sensor = Sensor::default();
            sensor.name[..name.len()].copy_from_slice(name.as_bytes());
            rx.selected = Some(sensor);
            assert_eq!(
                rx.update_policy(),
                if protect { KeepInitial } else { SensorTiming },
                "{name}"
            );
        }
    }

    #[test]
    fn forerunner_falls_back_only_after_the_link_had_a_chance_to_negotiate() {
        let mut rx = Receiver::new();
        rx.selected = Some(
            advertisement(b"\x0b\x09Forerunner", Address::default())
                .unwrap()
                .0,
        );
        rx.retries = 1;
        rx.failures[0] = Some(Problem::gap(
            Stage::Connecting,
            LINK_FAILED,
            false,
            true,
            350,
        ));
        assert_eq!(rx.update_policy(), KeepInitial);
        rx.failures[0] = Some(Problem::gap(Stage::Service, 0x208, false, true, 6000));
        assert_eq!(rx.update_policy(), SensorTiming);
        rx.last_drop = Some(StreamDrop {
            number: 2,
            code: 0x208,
            elapsed_seconds: 73,
            timeout_ms: 6000,
            last_update: None,
        });
        assert_eq!(rx.update_policy(), KeepInitial);
        rx.retries = 2;
        assert_eq!(rx.update_policy(), SensorTiming);
    }

    #[test]
    fn shorter_link_timeout_only_changes_the_first_reconnect_after_streaming() {
        let mut rx = Receiver::new();
        rx.retries = 1;
        assert_eq!(rx.update_policy(), SensorTiming);
        for (code, timeout_ms, expected) in [
            (0x208, 0, false),
            (0x208, 4000, true),
            (0x208, 6000, false),
            (0x208, 8000, false),
            (0x23e, 4000, false),
            (0x213, 4000, false),
        ] {
            rx.last_drop = Some(StreamDrop {
                number: 1,
                code,
                elapsed_seconds: 14,
                timeout_ms,
                last_update: None,
            });
            for retry in 0..=SETUP_RETRIES {
                rx.retries = retry;
                assert_eq!(
                    rx.update_policy(),
                    if expected && retry == 1 {
                        MinimumTimeout
                    } else {
                        SensorTiming
                    }
                );
            }
        }
    }

    #[test]
    fn stream_clock_uses_packet_timestamps_even_when_bpm_is_constant() {
        let mut rx = Receiver::new();
        rx.first_bpm_at = Some(19_000);
        rx.last = Some((Reading::Bpm(83), 19_000));
        assert_eq!(rx.stream_seconds(), 0);
        rx.last = Some((Reading::Bpm(83), 96_000));
        assert_eq!(rx.stream_seconds(), 77);
        assert_eq!(rx.reading(99_000), Some(Reading::Bpm(83)));
        assert_eq!(rx.stream_seconds(), 77);
        assert_eq!(rx.reading(101_000), None);
        rx.first_bpm_at = Some(108_000);
        rx.last = Some((Reading::Bpm(83), 108_000));
        assert_eq!(rx.stream_seconds(), 0);
    }

    #[test]
    fn stale_bpm_and_expired_setup_deadline_do_not_drop_a_stream() {
        let mut rx = Receiver::new();
        rx.stage = Stage::Receiving;
        rx.first_bpm_at = Some(28_000);
        rx.deadline = 30_000;
        rx.last = Some((Reading::Bpm(84), 28_000));
        assert_eq!(rx.reading(32_000), Some(Reading::Bpm(84)));
        assert_eq!(rx.reading(33_000), None);
        assert_eq!(rx.setup_timeout(33_000), None);
        assert_eq!(rx.setup_timeout(3_600_000), None);
    }

    #[test]
    fn local_deadlines_are_distinct_from_nimble_timeouts() {
        let stalled = Problem::new(Stage::Service, Cause::Stalled, false);
        let limit = Problem::new(Stage::Service, Cause::SetupLimit, false);
        let host = Problem::new(Stage::Service, Cause::Ble(13), false);
        assert_eq!(stalled.setup_outcome(1), Stage::Retrying(stalled));
        assert_eq!(stalled.details(&[]), "Service discovery  •  Stalled 5 s");
        assert_eq!(limit.details(&[]), "Service discovery  •  30 s limit");
        assert_eq!(host.details(&[]), "Service discovery  •  BLE 0x00D");
    }

    #[test]
    fn setup_disconnect_retries_twice_and_preserves_the_reason() {
        let problem = Problem::new(Stage::Receiving, Cause::Ble(0x213), false);
        assert_eq!(problem.step, "First reading");
        assert_eq!(problem.message(), "Sensor ended the connection");
        assert_eq!(problem.setup_outcome(0), Stage::Retrying(problem));
        assert_eq!(problem.setup_outcome(1), Stage::Retrying(problem));
        assert_eq!(problem.setup_outcome(2), Stage::Failed(problem));
    }

    #[test]
    fn later_link_failures_keep_the_original_setup_error_visible() {
        let first = Problem::new(Stage::Characteristics, Cause::Ble(0x208), false);
        let last = Problem::new(Stage::Connecting, Cause::Ble(LINK_FAILED), false);
        assert_eq!(last.message(), "Could not establish a link");
        assert_eq!(last.setup_outcome(2), Stage::Failed(last));
        let detail = last.details(&[Some(first), Some(last)]);
        assert!(detail.contains("Finding heart rate  •  BLE 0x208"));
        assert!(detail.contains("Connecting  •  BLE 0x23E"));
        assert_eq!(detail.lines().count(), 3);
        assert!(detail.contains("Attempt 3"));
        assert_eq!(last.details(&[None, None]), "Connecting  •  BLE 0x23E");
    }

    #[test]
    fn retries_are_due_half_a_second_then_one_second_after_failure() {
        let mut rx = Receiver::new();
        rx.since = 12_345;
        rx.retries = 1;
        assert!(!rx.retry_due(12_844));
        assert!(rx.retry_due(12_845));
        rx.retries = 2;
        assert!(!rx.retry_due(13_344));
        assert!(rx.retry_due(13_345));
    }

    #[test]
    fn other_sensors_keep_the_working_profile_after_a_live_timeout() {
        use nimble::Profile;
        let mut rx = Receiver::new();
        rx.selected = Some(Sensor::default());
        rx.reset_attempts(0);
        rx.stage = Stage::Connecting;
        let early = Problem::gap(Stage::Connecting, LINK_FAILED, false, true, 350);
        assert_eq!(rx.after_failure(early, 1_000), Stage::Retrying(early));
        assert_eq!(rx.profile, Profile::LongerInterval);
        rx.first_bpm_at = Some(2_000);
        rx.stage = Stage::Receiving;
        let timeout = Problem::gap(Stage::Receiving, 0x208, true, true, 14000);
        assert_eq!(rx.after_failure(timeout, 16_000), Stage::Retrying(timeout));
        assert_eq!(rx.profile, Profile::LongerInterval);
        assert_eq!(rx.retries, 0);
    }

    #[test]
    fn forerunner_timeout_discards_the_stream_profile_before_reconnecting() {
        let mut rx = Receiver::new();
        rx.selected = Some(
            advertisement(b"\x0b\x09Forerunner", Address::default())
                .unwrap()
                .0,
        );
        rx.stage = Stage::Receiving;
        rx.first_bpm_at = Some(2_000);
        rx.profile = nimble::Profile::Csa1;
        rx.working_params = Some(nimble::LinkParams::TEST_LINK);
        let timeout = Problem::gap(Stage::Receiving, 0x208, true, true, 16_000);
        assert_eq!(rx.after_failure(timeout, 17_000), Stage::Retrying(timeout));
        assert_eq!(rx.profile, nimble::Profile::Standard);
        assert_eq!(rx.working_params, None);
        assert_eq!(rx.deadline, 47_000);
    }

    #[test]
    fn timing_diagnostic_uses_the_host_timestamp_and_distinguishes_failure_from_rejection() {
        let mut timing = LinkTiming::default();
        timing.record(
            TimingUpdate::Request {
                timeout_ms: 4000,
                declined: true,
            },
            10_996,
        );
        assert_eq!(timing.requested_ms, Some(4000));
        assert_eq!(
            format!("{}", timing.last_update.unwrap()),
            "Timing request declined at 10 s"
        );
        timing.record(
            TimingUpdate::Result {
                status: 0,
                params: Some(nimble::LinkParams::TEST_LINK),
            },
            11_000,
        );
        assert_eq!(
            format!("{}", timing.last_update.unwrap()),
            "Timing update applied at 11 s"
        );
        let active = timing.active;
        timing.record(
            TimingUpdate::Result {
                status: 0x23b,
                params: None,
            },
            12_000,
        );
        assert_eq!(timing.active, active);
        assert_eq!(
            format!("{}", timing.last_update.unwrap()),
            "Timing update failed (0x23B) at 12 s"
        );
    }

    #[test]
    fn live_timeout_renews_the_budget_even_after_a_late_success_on_the_last_attempt() {
        let sensor = Sensor::default();
        let mut rx = Receiver::new();
        rx.selected = Some(sensor);
        rx.stage = Stage::Receiving;
        rx.first_bpm_at = Some(20_000);
        rx.deadline = 30_000;
        rx.retries = SETUP_RETRIES;
        rx.enumerate_services = true;
        rx.wifi = WifiTrial::Paused;
        let old = Problem::new(Stage::Service, Cause::Stalled, false);
        rx.failures.fill(Some(old));
        let timeout = Problem::gap(Stage::Receiving, 0x208, true, true, 125_000);
        assert_eq!(timeout.to_string(), "Streaming  •  BLE 0x208");
        assert_eq!(rx.after_failure(timeout, 125_000), Stage::Retrying(timeout));
        assert_eq!(rx.deadline, 125_000 + SETUP_SECONDS * 1000);
        assert_eq!(rx.retries, 0);
        assert!(rx.failures.iter().all(Option::is_none));
        assert!(!rx.enumerate_services);
        assert_eq!(rx.selected, Some(sensor));
        assert_eq!(rx.wifi, WifiTrial::Paused);
    }

    #[test]
    fn repeated_timeouts_without_a_new_bpm_do_not_renew_recovery() {
        let mut rx = Receiver::new();
        rx.stage = Stage::Connecting;
        rx.selected = Some(Sensor::default());
        rx.deadline = 90_000;
        rx.retries = 1;
        let timeout = Problem::gap(Stage::Connecting, 0x208, false, true, 6000);
        assert_eq!(rx.after_failure(timeout, 74_000), Stage::Retrying(timeout));
        assert_eq!(rx.deadline, 90_000);
        assert_eq!(rx.after_failure(timeout, 90_000), Stage::Failed(timeout));
        rx.retries = SETUP_RETRIES;
        assert_eq!(rx.after_failure(timeout, 80_000), Stage::Failed(timeout));
    }

    #[test]
    fn access_denied_and_deliberately_ended_streams_do_not_reconnect() {
        let denied = Problem::new(Stage::Subscribing, Cause::Ble(0x105), false);
        assert_eq!(denied.step, "Enabling notifications");
        assert_eq!(denied.setup_outcome(0), Stage::Failed(denied));
        let mut rx = Receiver::new();
        rx.selected = Some(Sensor::default());
        rx.first_bpm_at = Some(1_000);
        rx.stage = Stage::Receiving;
        rx.deadline = 30_000;
        for code in [0x213, 0x215, 0x216, 0x105] {
            let ended = Problem::new(Stage::Receiving, Cause::Ble(code), true);
            assert_eq!(ended.step, "Streaming");
            assert_eq!(rx.after_failure(ended, 5_000), Stage::Failed(ended));
            assert_eq!(rx.deadline, 30_000);
        }
    }

    #[test]
    fn only_heart_rate_service_advertisements_make_the_picker() {
        let addr = Address::default();
        for packet in [
            &[5, 2, 0x0f, 0x18, 0x0d, 0x18][..],
            &[3, 3, 0x0d, 0x18],
            &[4, 0x16, 0x0d, 0x18, 1],
            &[
                17, 7, 0xfb, 0x34, 0x9b, 0x5f, 0x80, 0, 0, 0x80, 0, 0x10, 0, 0, 0x0d, 0x18, 0, 0,
            ],
        ] {
            assert!(advertisement(packet, addr).unwrap().1);
        }
        for packet in [
            &[][..],
            &[0],
            &[3, 3, 0x0d],
            &[3, 3, 0x0f, 0x18],
            &[3, 0xff, 0x0d, 0x18],
            &[3, 9, 0xff, 0xff],
            &[3, 9, b'A', 0],
        ] {
            assert!(advertisement(packet, addr).is_none());
        }
    }

    #[test]
    fn scan_responses_merge_in_either_order_without_reordering_sensors() {
        let mut scan = Scan::default();
        let mut observe = |id, packet: &[u8]| {
            let addr = Address {
                kind: 1,
                bytes: [id, 0x42, 0, 0, 0, 0],
            };
            let (sensor, hr) = advertisement(packet, addr).unwrap();
            scan.observe(sensor, hr)
        };
        let service = &[3, 3, 0x0d, 0x18];
        let name = &[7, 9, b'G', b'a', b'r', b'm', b'i', b'n'];
        assert_eq!(observe(1, name), None);
        for _ in 0..40 {
            assert_eq!(observe(2, name), None);
        }
        assert_eq!(observe(1, service), Some(0));
        assert_eq!(observe(2, service), Some(1));
        assert_eq!(observe(2, name), None);
        assert_eq!(observe(3, service), Some(2));
        assert_eq!(observe(3, name), Some(2));
        assert_eq!(observe(1, service), None);
        assert_eq!(scan.sensors.len(), 3);
        assert_eq!(scan.sensors[0].title(), "Garmin");
        assert_eq!(scan.sensors[1].title(), "Garmin");
        assert_eq!(scan.sensors[2].title(), "Garmin");
        assert_ne!(scan.sensors[0].id(), scan.sensors[1].id());
    }

    #[test]
    fn decodes_rate_width_contact_and_optional_fields() {
        use Reading::*;
        assert_eq!(measurement(&[0, 72]), Some(Bpm(72)));
        assert_eq!(measurement(&[0x1e, 88, 1, 0, 3, 2]), Some(Bpm(88)));
        assert_eq!(measurement(&[0x07, 0x04, 0x01]), Some(Bpm(260)));
        assert_eq!(measurement(&[4, 88]), Some(NoContact));
        assert_eq!(measurement(&[0, 0]), Some(Waiting));
        assert_eq!(measurement(&[]), None);
        assert_eq!(measurement(&[0]), None);
        assert_eq!(measurement(&[1, 90]), None);
    }

    #[test]
    fn descriptor_discovery_stops_before_the_next_characteristic() {
        let mut handles = Handles {
            start: 1,
            end: 20,
            ..Handles::default()
        };
        handles.characteristic(2, 3, false);
        handles.characteristic(5, 6, true);
        handles.characteristic(9, 10, false);
        handles.characteristic(12, 13, false);
        assert_eq!((handles.value, handles.end), (6, 8));
    }

    #[test]
    fn stale_readings_clear_and_new_samples_can_resume() {
        let mut rx = Receiver::new();
        assert_eq!(rx.reading(0), None);
        rx.last = Some((Reading::Bpm(82), 40_000));
        assert_eq!(rx.reading(44_000), Some(Reading::Bpm(82)));
        assert_eq!(rx.reading(45_000), None);
        rx.last = Some((Reading::Bpm(75), 47_000));
        assert_eq!(rx.reading(47_000), Some(Reading::Bpm(75)));
    }
}
