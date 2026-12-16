//! ESP-IDF 6.2 NimBLE client bindings. Only prefixes read by the callbacks
//! are represented here. All incoming pointers are borrowed for one callback.
use super::transport::{Arg, FAILED, HOST, RUNNING, millis, post};
use super::{
    Address, CCCD, Event, HEART_RATE, MEASUREMENT, Stage, TimingUpdate, advertisement, measurement,
};
use core::{
    ffi::{CStr, c_char, c_int, c_void},
    ptr,
    sync::atomic::Ordering::{Acquire, Release},
};

type GapCallback = unsafe extern "C" fn(*const GapEvent, Arg) -> c_int;
type GattCallback<T> = unsafe extern "C" fn(u16, *const Error, *const T, Arg) -> c_int;
type DescriptorCallback =
    unsafe extern "C" fn(u16, *const Error, u16, *const Descriptor, Arg) -> c_int;

const DEVICE_NAME: &CStr = c"Mosaic";
const NAME_DURATION_MS: i32 = 30_000;

// ESP-IDF's ble_gap_adv_params. Zero modes select ADV_NONCONN_IND.
#[repr(C)]
#[derive(Default)]
struct AdvertisingParams {
    connection_mode: u8,
    discovery_mode: u8,
    interval_min: u16,
    interval_max: u16,
    channel_map: u8,
    filter_policy: u8,
    flags: u8,
}

#[repr(C)]
struct ScanParams {
    interval: u16,
    window: u16,
    policy: u8,
    flags: u8,
}

// ESP-IDF's struct ble_gap_conn_params.
#[repr(C)]
struct ConnectionParams {
    scan_interval: u16,
    scan_window: u16,
    interval_min: u16,
    interval_max: u16,
    latency: u16,
    supervision_timeout: u16,
    event_length_min: u16,
    event_length_max: u16,
}

pub(super) const SUPERVISION_MS: u32 = 6000;

// The controller scans for the selected peer as part of LE Create Connection.
// Use a full 10 ms window on every attempt. Picker scanning is independent.
const HEART_RATE_PARAMS: ConnectionParams = ConnectionParams {
    scan_interval: 16, // 0.625 ms units
    scan_window: 16,
    interval_min: 10, // 1.25 ms units
    interval_max: 20,
    latency: 0,
    supervision_timeout: (SUPERVISION_MS / 10) as u16,
    event_length_min: 0,
    event_length_max: 0,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Profile {
    #[default]
    Standard,
    LongerInterval,
    Csa1,
}

impl Profile {
    pub(super) fn next(self) -> Self {
        match self {
            Self::Standard => Self::LongerInterval,
            Self::LongerInterval => Self::Csa1,
            Self::Csa1 => Self::Standard,
        }
    }

    fn params(self, previous: Option<LinkParams>, prefer_six_seconds: bool) -> ConnectionParams {
        if let Some(link) = previous {
            return ConnectionParams {
                interval_min: link.interval,
                interval_max: link.interval,
                latency: link.latency,
                supervision_timeout: requested_timeout(
                    link.supervision_timeout,
                    prefer_six_seconds,
                ),
                ..HEART_RATE_PARAMS
            };
        }
        match self {
            Self::LongerInterval => ConnectionParams {
                interval_min: 24, // 30–50 ms
                interval_max: 40,
                ..HEART_RATE_PARAMS
            },
            Self::Standard | Self::Csa1 => HEART_RATE_PARAMS,
        }
    }
}

// Controller-confirmed values in BLE units (1.25 ms, events, 10 ms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LinkParams {
    interval: u16,
    latency: u16,
    supervision_timeout: u16,
}

impl LinkParams {
    #[cfg(test)]
    pub(super) const TEST_LINK: Self = Self {
        interval: 36,
        latency: 3,
        supervision_timeout: 400,
    };

    pub(super) fn timeout_ms(self) -> u32 {
        u32::from(self.supervision_timeout) * 10
    }
}

#[repr(C)]
struct GapEvent {
    kind: u8,
    data: GapData,
}

#[repr(C)]
union GapData {
    connect: Connect,
    disconnect: Disconnect,
    update_request: UpdateRequest,
    disc: Report,
    notify_rx: Notification,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Connect {
    status: c_int,
    handle: u16,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Disconnect {
    reason: c_int,
    conn: ConnectionDescriptor,
}

// ble_gap_conn_find writes the full ESP-IDF 6.2 ble_gap_conn_desc.
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct ConnectionDescriptor {
    security_state: u32,
    addresses: [Address; 4],
    handle: u16,
    interval: u16,
    latency: u16,
    supervision_timeout: u16,
    role: u8,
    master_clock_accuracy: u8,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct UpdateRequest {
    peer: *const UpdateParams,
    local: *mut UpdateParams,
    handle: u16,
}

#[repr(C)]
struct UpdateParams {
    interval_min: u16,
    interval_max: u16,
    latency: u16,
    supervision_timeout: u16,
    event_length_min: u16,
    event_length_max: u16,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Report {
    kind: u8,
    len: u8,
    address: Address,
    rssi: i8,
    data: *const u8,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct Notification {
    mbuf: Arg,
    attribute: u16,
    connection: u16,
}

#[repr(C)]
struct Error {
    status: u16,
    handle: u16,
}

#[repr(C)]
struct Service {
    start: u16,
    end: u16,
    uuid: Uuid,
}

#[repr(C)]
struct Uuid16 {
    kind: u8,
    value: u16,
}

// ble_uuid_any_t is a union aligned to four bytes, even for 16-bit UUIDs.
#[repr(C, align(4))]
struct Uuid(Uuid16);

#[repr(C)]
struct Characteristic {
    definition: u16,
    value: u16,
    properties: u8,
    uuid: Uuid,
}

#[repr(C)]
struct Descriptor {
    handle: u16,
    uuid: Uuid,
}

unsafe extern "C" {
    fn printf(format: *const c_char, ...) -> c_int;
    fn nimble_port_init() -> c_int;
    fn ble_svc_gap_init();
    fn ble_svc_gap_device_name_set(name: *const c_char) -> c_int;
    fn ble_svc_gap_device_name() -> *const c_char;
    fn ble_svc_gatt_init();
    fn ble_store_config_init();
    fn nimble_port_deinit() -> c_int;
    fn nimble_port_freertos_init(task: extern "C" fn(Arg)) -> c_int;
    fn nimble_port_run();
    fn nimble_port_freertos_deinit();
    fn ble_hs_synced() -> c_int;
    fn ble_hs_util_ensure_addr(random: c_int) -> c_int;
    fn ble_hs_id_copy_addr(kind: u8, addr: *mut u8, nrpa: *mut c_int) -> c_int;
    fn ble_hs_id_infer_auto(privacy: c_int, kind: *mut u8) -> c_int;
    fn ble_gap_adv_set_data(data: *const u8, len: c_int) -> c_int;
    fn ble_gap_adv_start(
        own: u8,
        direct: *const Address,
        ms: i32,
        params: *const AdvertisingParams,
        cb: Option<GapCallback>,
        arg: Arg,
    ) -> c_int;
    fn ble_gap_adv_active() -> c_int;
    fn ble_gap_adv_stop() -> c_int;
    fn ble_gap_disc(
        own: u8,
        ms: i32,
        params: *const ScanParams,
        cb: GapCallback,
        arg: Arg,
    ) -> c_int;
    fn ble_gap_disc_active() -> c_int;
    fn ble_gap_disc_cancel() -> c_int;
    fn ble_gap_set_chan_select(select: u8) -> c_int;
    fn ble_gap_connect(
        own: u8,
        addr: *const Address,
        ms: i32,
        params: *const ConnectionParams,
        cb: GapCallback,
        arg: Arg,
    ) -> c_int;
    fn ble_gap_conn_cancel() -> c_int;
    fn ble_gap_conn_active() -> c_int;
    fn ble_gap_conn_find(handle: u16, desc: *mut ConnectionDescriptor) -> c_int;
    fn ble_gap_terminate(conn: u16, reason: u8) -> c_int;
    fn ble_hs_mbuf_to_flat(mbuf: Arg, data: *mut u8, max: u16, len: *mut u16) -> c_int;
    fn ble_gattc_disc_svc_by_uuid(
        conn: u16,
        uuid: *const Uuid16,
        cb: GattCallback<Service>,
        arg: Arg,
    ) -> c_int;
    fn ble_gattc_disc_all_svcs(conn: u16, cb: GattCallback<Service>, arg: Arg) -> c_int;
    fn ble_gattc_disc_all_chrs(
        conn: u16,
        first: u16,
        last: u16,
        cb: GattCallback<Characteristic>,
        arg: Arg,
    ) -> c_int;
    fn ble_gattc_disc_all_dscs(
        conn: u16,
        value: u16,
        last: u16,
        cb: DescriptorCallback,
        arg: Arg,
    ) -> c_int;
    fn ble_gattc_write_flat(
        conn: u16,
        handle: u16,
        data: *const u8,
        len: u16,
        cb: GattCallback<c_void>,
        arg: Arg,
    ) -> c_int;

}

pub(super) extern "C" fn initialize(arg: Arg) {
    unsafe {
        drop(alloc::boxed::Box::from_raw(arg.cast::<()>()));
        let ok = if nimble_port_init() != 0 {
            false
        } else {
            // The watch can read the central's GAP Device Name (0x2A00)
            // over the HR connection, even after advertising has stopped.
            ble_svc_gap_init();
            ble_svc_gatt_init();
            ble_store_config_init();
            let rc = ble_svc_gap_device_name_set(DEVICE_NAME.as_ptr());
            let name = ble_svc_gap_device_name();
            let named = !name.is_null() && CStr::from_ptr(name) == DEVICE_NAME;
            if !named {
                printf(
                    c"mosaic: NimBLE device name setup failed (%d)\n".as_ptr(),
                    rc,
                );
            }
            let started = named && nimble_port_freertos_init(host) == 0;
            if !started {
                nimble_port_deinit();
            }
            started
        };
        HOST.store(if ok { RUNNING } else { FAILED }, Release);
        crate::device::vTaskDelete(ptr::null_mut());
    }
}

extern "C" fn host(_: Arg) {
    unsafe {
        nimble_port_run();
        nimble_port_freertos_deinit();
    }
}

pub(super) fn ready() -> bool {
    // Cancelling a connection is asynchronous. Scanning before the controller
    // acknowledges the cancellation returns BLE_HS_EBUSY.
    HOST.load(Acquire) == RUNNING && unsafe { ble_hs_synced() != 0 && ble_gap_conn_active() == 0 }
}

fn own_address() -> Result<u8, c_int> {
    // Keep the same local identity for discovery and all connection attempts.
    unsafe {
        if ble_hs_id_copy_addr(0, ptr::null_mut(), ptr::null_mut()) == 0 {
            return Ok(0);
        }
        let rc = ble_hs_util_ensure_addr(0);
        if rc != 0 {
            return Err(rc);
        }
        let mut own = 0;
        let rc = ble_hs_id_infer_auto(0, &mut own);
        if rc == 0 { Ok(own) } else { Err(rc) }
    }
}

fn name_packet() -> [u8; 5 + DEVICE_NAME.to_bytes().len()] {
    let name = DEVICE_NAME.to_bytes();
    let mut packet = [0; 5 + DEVICE_NAME.to_bytes().len()];
    // LE-only flags, then Complete Local Name. No service or HR payload.
    packet[..5].copy_from_slice(&[2, 0x01, 0x04, 1 + name.len() as u8, 0x09]);
    packet[5..].copy_from_slice(name);
    packet
}

fn announce_name(own: u8) {
    let packet = name_packet();
    let params = AdvertisingParams {
        interval_min: 800, // 500–600 ms in 0.625 ms units
        interval_max: 960,
        ..Default::default()
    };
    unsafe {
        let mut rc = ble_gap_adv_set_data(packet.as_ptr(), packet.len() as c_int);
        if rc == 0 {
            rc = ble_gap_adv_start(
                own,
                ptr::null(),
                NAME_DURATION_MS,
                &params,
                None,
                ptr::null_mut(),
            );
        }
        if rc != 0 {
            // The watch can still read the name over the connection.
            printf(
                c"mosaic: NimBLE name advertising failed (%d)\n".as_ptr(),
                rc,
            );
        }
    }
}

fn stop_picker() -> Result<(), c_int> {
    const ALREADY_STOPPED: c_int = 2; // BLE_HS_EALREADY
    let mut result = Ok(());
    unsafe {
        if ble_gap_adv_active() != 0 {
            let rc = ble_gap_adv_stop();
            if !matches!(rc, 0 | ALREADY_STOPPED) {
                result = Err(rc);
            }
        }
        if ble_gap_disc_active() != 0 {
            let rc = ble_gap_disc_cancel();
            if !matches!(rc, 0 | ALREADY_STOPPED) {
                return Err(rc);
            }
        }
    }
    result
}

pub(super) fn scan(id: usize) -> c_int {
    // Active discovery collects names and services for the picker only.
    if let Err(rc) = stop_picker() {
        return rc;
    }
    let params = ScanParams {
        interval: 96,
        window: 48,
        policy: 0,
        flags: 0,
    };
    let own = match own_address() {
        Ok(own) => own,
        Err(rc) => return rc,
    };
    let rc = unsafe { ble_gap_disc(own, i32::MAX, &params, gap, id as Arg) };
    if rc == 0 {
        announce_name(own);
    }
    rc
}

// This S31 setting is controller-wide. Only switch it between connections,
// after scanning stops. The next normal connection must restore auto selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Channels {
    #[default]
    Auto,
    Csa1,
    Rejected(c_int),
}

impl Channels {
    fn select(&mut self, profile: Profile, set: impl FnOnce(u8) -> c_int) -> Result<(), c_int> {
        // Espressif vendor command 0x0112: 0 = automatic, 1 = CSA #1.
        if profile == Profile::Csa1 {
            if *self != Self::Csa1 {
                // A controller without this command can still try a normal link.
                *self = match set(1) {
                    0 => Self::Csa1,
                    rc => Self::Rejected(rc),
                };
            }
        } else {
            if *self == Self::Csa1 {
                let rc = set(0);
                if rc != 0 {
                    return Err(rc); // Keep tracking the override until reset succeeds.
                }
            }
            *self = Self::Auto;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UpdatePolicy {
    SensorTiming,
    MinimumTimeout,
    KeepInitial,
}

pub(super) fn connect(
    id: usize,
    address: &Address,
    channels: &mut Channels,
    profile: Profile,
    previous: Option<LinkParams>,
    policy: UpdatePolicy,
) -> c_int {
    // A previous cancellation may have failed. Never change controller-wide
    // channel selection or start a connection with the picker still running.
    if let Err(rc) = stop_picker() {
        return rc;
    }
    if let Err(rc) = channels.select(profile, |mode| unsafe { ble_gap_set_chan_select(mode) }) {
        return rc;
    }
    let own = match own_address() {
        Ok(own) => own,
        Err(rc) => return rc,
    };
    let params = profile.params(previous, policy != UpdatePolicy::SensorTiming);
    // Bind the policy to the connection so a late callback never sees a
    // different sensor's retry state. NimBLE needs the reply synchronously.
    let callback: GapCallback = match policy {
        UpdatePolicy::SensorTiming => gap,
        UpdatePolicy::MinimumTimeout => gap_minimum_timeout,
        UpdatePolicy::KeepInitial => gap_keep_initial,
    };
    unsafe { ble_gap_connect(own, address, 10_000, &params, callback, id as Arg) }
}

pub(super) fn cancel(receiver: &super::Receiver) {
    let stage = receiver.stage;
    if let Some(handle) = receiver.connection {
        disconnect(handle);
    } else if matches!(stage, Stage::Scanning | Stage::Pick) {
        let _ = stop_picker();
    } else if stage == Stage::Connecting {
        unsafe { ble_gap_conn_cancel() };
    }
}

pub(super) fn disconnect(handle: u16) {
    // HCI Remote User Terminated Connection
    unsafe { ble_gap_terminate(handle, 0x13) };
}

pub(super) fn find_service(id: usize, conn: u16, enumerate: bool) -> c_int {
    // On a discovery failure use Read By Group Type instead of repeating a failed
    // Find By Type Value request. Both callbacks report the service UUID.
    if enumerate {
        return unsafe { ble_gattc_disc_all_svcs(conn, service, id as Arg) };
    }
    let uuid = Uuid16 {
        kind: 16,
        value: HEART_RATE,
    };
    unsafe { ble_gattc_disc_svc_by_uuid(conn, &uuid, service, id as Arg) }
}

pub(super) fn characteristics(id: usize, conn: u16, first: u16, last: u16) -> c_int {
    unsafe { ble_gattc_disc_all_chrs(conn, first, last, characteristic, id as Arg) }
}

pub(super) fn descriptors(id: usize, conn: u16, value: u16, last: u16) -> c_int {
    unsafe { ble_gattc_disc_all_dscs(conn, value, last, descriptor, id as Arg) }
}

pub(super) fn subscribe(id: usize, conn: u16, cccd: u16) -> c_int {
    unsafe { ble_gattc_write_flat(conn, cccd, [1, 0].as_ptr(), 2, written, id as Arg) }
}

fn active_params(handle: u16) -> Option<LinkParams> {
    let mut desc = ConnectionDescriptor::default();
    let rc = unsafe { ble_gap_conn_find(handle, &mut desc) };
    if rc != 0 || desc.interval == 0 || desc.supervision_timeout == 0 {
        return None;
    }
    let active = LinkParams {
        interval: desc.interval,
        latency: desc.latency,
        supervision_timeout: desc.supervision_timeout,
    };
    unsafe {
        printf(
            c"mosaic: BLE link interval=%u us latency=%u timeout=%u ms\n".as_ptr(),
            u32::from(active.interval) * 1250,
            u32::from(active.latency),
            active.timeout_ms(),
        );
    }
    Some(active)
}

fn requested_timeout(timeout: u16, prefer_six_seconds: bool) -> u16 {
    if prefer_six_seconds {
        timeout.max(HEART_RATE_PARAMS.supervision_timeout)
    } else {
        timeout
    }
}

impl UpdateRequest {
    unsafe fn reply(&self, policy: UpdatePolicy) -> Option<(u32, c_int)> {
        const UNACCEPTABLE_CONNECTION_PARAMETERS: c_int = 0x3b;
        let timeout = unsafe { self.peer.as_ref()? }.supervision_timeout;
        let ms = u32::from(timeout) * 10;
        // Keep the 955's original interval and latency together. Repeated
        // drops were observed when only the timeout was raised.
        if policy == UpdatePolicy::KeepInitial && (1..SUPERVISION_MS).contains(&ms) {
            return Some((ms, UNACCEPTABLE_CONNECTION_PARAMETERS));
        }
        if policy == UpdatePolicy::MinimumTimeout
            && let Some(local) = unsafe { self.local.as_mut() }
        {
            local.supervision_timeout = requested_timeout(timeout, true);
        }
        Some((ms, 0))
    }
}

unsafe extern "C" fn gap(raw: *const GapEvent, arg: Arg) -> c_int {
    unsafe { handle_gap(raw, arg, UpdatePolicy::SensorTiming) }
}

unsafe extern "C" fn gap_minimum_timeout(raw: *const GapEvent, arg: Arg) -> c_int {
    unsafe { handle_gap(raw, arg, UpdatePolicy::MinimumTimeout) }
}

unsafe extern "C" fn gap_keep_initial(raw: *const GapEvent, arg: Arg) -> c_int {
    unsafe { handle_gap(raw, arg, UpdatePolicy::KeepInitial) }
}

unsafe fn handle_gap(raw: *const GapEvent, arg: Arg, policy: UpdatePolicy) -> c_int {
    const CONNECT: u8 = 0;
    const DISCONNECT: u8 = 1;
    const CONN_UPDATE: u8 = 3;
    const CONN_UPDATE_REQ: u8 = 4;
    const L2CAP_UPDATE_REQ: u8 = 5;
    const DISC: u8 = 7;
    const DISC_COMPLETE: u8 = 8;
    const NOTIFY_RX: u8 = 12;
    unsafe {
        let e = &*raw;
        match e.kind {
            DISC => {
                let report = &e.data.disc;
                // Connectable undirected advertising or its active scan response.
                if matches!(report.kind, 0 | 4) && !report.data.is_null() && report.len <= 31 {
                    let bytes = core::slice::from_raw_parts(report.data, report.len.into());
                    if let Some((mut sensor, hr)) = advertisement(bytes, report.address) {
                        sensor.signal = (report.rssi != 127).then_some(report.rssi);
                        post(arg, Event::Found(sensor, hr));
                    }
                }
            }
            DISC_COMPLETE => post(arg, Event::ScanDone),
            CONNECT if e.data.connect.status == 0 => post(
                arg,
                Event::Connected {
                    handle: e.data.connect.handle,
                    at_ms: millis(),
                    params: active_params(e.data.connect.handle),
                },
            ),
            CONN_UPDATE_REQ | L2CAP_UPDATE_REQ => {
                let req = &e.data.update_request;
                if let Some((timeout_ms, reply)) = req.reply(policy) {
                    post(
                        arg,
                        Event::Timing {
                            handle: req.handle,
                            at_ms: millis(),
                            update: TimingUpdate::Request {
                                timeout_ms,
                                declined: reply != 0,
                            },
                        },
                    );
                    return reply;
                }
            }
            // conn_update and connect have the same status/handle layout.
            // A request alone doesn't tell us what the controller applied.
            CONN_UPDATE => {
                let Connect { handle, status } = e.data.connect;
                let at_ms = millis();
                if status != 0 {
                    printf(
                        c"mosaic: BLE parameter update failed (0x%03X)\n".as_ptr(),
                        status as u32,
                    );
                }
                // A failed update can leave the prior link fully usable.
                post(
                    arg,
                    Event::Timing {
                        handle,
                        at_ms,
                        update: TimingUpdate::Result {
                            status,
                            params: active_params(handle),
                        },
                    },
                );
            }
            CONNECT | DISCONNECT => {
                // Timestamp on the host task before the LVGL queue adds latency.
                let (code, disconnect_timeout) = if e.kind == DISCONNECT {
                    (
                        e.data.disconnect.reason,
                        Some(e.data.disconnect.conn.supervision_timeout),
                    )
                } else {
                    (e.data.connect.status, None)
                };
                post(
                    arg,
                    Event::GapFailure {
                        code,
                        disconnect_timeout,
                        at_ms: millis(),
                    },
                );
            }
            NOTIFY_RX => {
                let n = &e.data.notify_rx;
                let mut prefix = [0; 3];
                let mut len = 0;
                let rc = ble_hs_mbuf_to_flat(n.mbuf, prefix.as_mut_ptr(), 3, &mut len);
                // BLE_HS_EMSGSIZE means the prefix was copied and optional fields remain.
                if matches!(rc, 0 | 4)
                    && let Some(reading) = measurement(&prefix[..usize::from(len)])
                {
                    post(arg, Event::Sample(n.attribute, reading, millis()));
                }
            }
            _ => {}
        }
    }
    0
}

fn complete(arg: Arg, status: u16) {
    const BLE_HS_EDONE: u16 = 14;
    post(
        arg,
        if status == BLE_HS_EDONE {
            Event::Done
        } else {
            Event::Failed(status.into())
        },
    );
}

unsafe extern "C" fn service(_: u16, error: *const Error, item: *const Service, arg: Arg) -> c_int {
    unsafe {
        if (*error).status != 0 {
            complete(arg, (*error).status);
        } else if (*item).uuid.0.kind == 16 && (*item).uuid.0.value == HEART_RATE {
            post(arg, Event::Service((*item).start, (*item).end));
            // A nonzero callback return ends this procedure without another
            // ATT request or EDONE callback. The match advances the receiver.
            return 1;
        }
    }
    0
}

unsafe extern "C" fn characteristic(
    _: u16,
    error: *const Error,
    item: *const Characteristic,
    arg: Arg,
) -> c_int {
    unsafe {
        if (*error).status == 0 {
            let c = &*item;
            post(
                arg,
                Event::Characteristic {
                    definition: c.definition,
                    value: c.value,
                    measurement: c.uuid.0.kind == 16
                        && c.uuid.0.value == MEASUREMENT
                        && c.properties & 0x10 != 0,
                },
            );
        } else {
            complete(arg, (*error).status);
        }
    }
    0
}

unsafe extern "C" fn descriptor(
    _: u16,
    error: *const Error,
    _: u16,
    item: *const Descriptor,
    arg: Arg,
) -> c_int {
    unsafe {
        if (*error).status != 0 {
            complete(arg, (*error).status);
        } else if (*item).uuid.0.kind == 16 && (*item).uuid.0.value == CCCD {
            post(arg, Event::Descriptor((*item).handle));
            return 1; // Only the measurement's own CCCD is in range.
        }
    }
    0
}

unsafe extern "C" fn written(_: u16, error: *const Error, _: *const c_void, arg: Arg) -> c_int {
    let status = unsafe { (*error).status };
    post(
        arg,
        if status == 0 {
            Event::Done
        } else {
            Event::Failed(status.into())
        },
    );
    0
}

#[cfg(test)]
mod tests {
    use super::{
        Address, Channels, ConnectionDescriptor, DEVICE_NAME, Disconnect, LinkParams, Profile,
        UpdateParams, UpdatePolicy, UpdateRequest, advertisement, name_packet,
    };

    #[test]
    fn picker_broadcasts_the_gap_name_without_a_heart_rate_service() {
        let packet = name_packet();
        assert_eq!(&packet, b"\x02\x01\x04\x07\x09Mosaic");
        let (receiver, hr) = advertisement(&packet, Address::default()).unwrap();
        assert_eq!(receiver.title().as_bytes(), DEVICE_NAME.to_bytes());
        assert!(!hr);
    }

    #[test]
    fn channel_override_is_scoped_to_repeated_link_failures() {
        let mut mode = Channels::Auto;
        for profile in [Profile::Standard, Profile::LongerInterval] {
            mode.select(profile, |_| panic!("normal attempts use auto"))
                .unwrap();
        }
        mode.select(Profile::Csa1, |n| {
            assert_eq!(n, 1);
            0
        })
        .unwrap();
        assert_eq!(mode, Channels::Csa1);
        assert_eq!(mode.select(Profile::Standard, |_| 15), Err(15));
        assert_eq!(mode, Channels::Csa1);
        mode.select(Profile::Standard, |n| {
            assert_eq!(n, 0);
            0
        })
        .unwrap();
        assert_eq!(mode, Channels::Auto);
    }

    #[test]
    fn unsupported_channel_override_allows_an_ordinary_last_attempt() {
        let mut mode = Channels::Auto;
        mode.select(Profile::Csa1, |_| 0x201).unwrap();
        assert_eq!(mode, Channels::Rejected(0x201));
        mode.select(Profile::Standard, |_| panic!("no override to reset"))
            .unwrap();
        assert_eq!(mode, Channels::Auto);
    }

    #[test]
    fn heart_rate_scan_and_connection_timing() {
        let mut profile = Profile::Standard;
        for range in [(10, 20), (24, 40), (10, 20)] {
            let p = profile.params(None, true);
            assert_eq!(p.scan_window, 16);
            assert_eq!(p.scan_interval, p.scan_window);
            assert_eq!((p.interval_min, p.interval_max), range);
            assert_eq!(p.latency, 0);
            assert_eq!(p.supervision_timeout, 600);
            profile = profile.next();
        }
    }

    #[test]
    fn timing_fields_match_idf_connection_descriptor_and_update_request() {
        assert_eq!(size_of::<ConnectionDescriptor>(), 44);
        assert_eq!(core::mem::offset_of!(Disconnect, conn), 4);
        assert_eq!(
            core::mem::offset_of!(ConnectionDescriptor, supervision_timeout),
            38
        );
        assert_eq!(core::mem::offset_of!(UpdateParams, supervision_timeout), 6);
    }

    #[test]
    fn forerunner_declines_shorter_updates_without_rewriting_the_offer() {
        use UpdatePolicy::*;
        for (policy, timeout, expected, reply) in [
            (KeepInitial, 400, 400, 0x3b),
            (KeepInitial, 599, 599, 0x3b),
            (KeepInitial, 600, 600, 0),
            (KeepInitial, 800, 800, 0),
            (MinimumTimeout, 400, 600, 0),
            (MinimumTimeout, 800, 800, 0),
            (SensorTiming, 400, 400, 0),
        ] {
            let peer = UpdateParams {
                interval_min: 24,
                interval_max: 40,
                latency: 4,
                supervision_timeout: timeout,
                event_length_min: 1,
                event_length_max: 2,
            };
            let mut local = UpdateParams { ..peer };
            let request = UpdateRequest {
                peer: &peer,
                local: &mut local,
                handle: 1,
            };
            assert_eq!(
                unsafe { request.reply(policy) },
                Some((u32::from(timeout) * 10, reply))
            );
            assert_eq!(
                (local.interval_min, local.interval_max, local.latency),
                (24, 40, 4)
            );
            assert_eq!((local.event_length_min, local.event_length_max), (1, 2));
            assert_eq!(local.supervision_timeout, expected);
            assert_eq!(peer.supervision_timeout, timeout);
        }
    }

    #[test]
    fn reconnect_reuses_the_controller_interval_and_latency() {
        let link = LinkParams::TEST_LINK;
        let p = Profile::LongerInterval.params(Some(link), true);
        assert_eq!((p.interval_min, p.interval_max, p.latency), (36, 36, 3));
        assert_eq!(p.supervision_timeout, 600);
        assert_eq!(p.scan_interval, p.scan_window);
        assert_eq!(
            Profile::Standard
                .params(Some(link), false)
                .supervision_timeout,
            400
        );
    }
}
