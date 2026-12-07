use super::{
    NEARBY_INTERVAL_SECS, Plane, QUIET_INTERVAL_SECS,
    alerts::History,
    api, routes,
    settings::{self, Config},
};
use crate::{
    dashboard::{
        Widget, dashboard_group, dashboard_label, dashboard_set_visible, dashboard_style_home,
    },
    device::{seconds, spawn, vTaskDelete, with_display},
    lvgl::*,
    pairing::{self, Session},
    server_settings::button,
    settings::Row,
};
use alloc::{boxed::Box, format, sync::Arc, vec::Vec};
use core::{ptr, sync::atomic::Ordering};

unsafe extern "C" {
    fn lv_obj_get_child(obj: Widget, index: i32) -> Widget;
    fn lv_obj_get_screen(obj: Widget) -> Widget;
}

pub(crate) struct Flights {
    settings_subtitle: Widget,
    config: Option<Config>,
    dashboard: Widget,
    management: Widget,
    pairing: Widget,
    qr: Widget,
    address: Widget,
    summary: Widget,
    toggle_label: Widget,
    note: Widget,
    panel: Widget,
    title: Widget,
    origin: Widget,
    destination: Widget,
    details: Widget,
    distance: Widget,
    face: Widget,
    session: Option<Arc<Session>>,
    online: bool,
    ready: bool,
    generation: u32,
    fetching: bool,
    next: i64,
    quota_until: i64,
    planes: Vec<Plane>,
    routes: routes::Cache,
    route_fetching: bool,
    alert_history: Option<History>,
    rotation_started: i64,
    displayed: Option<usize>,
}

pub(crate) unsafe fn install(home: Widget, face_slot: Widget, entry: Row) -> *mut Flights {
    unsafe {
        let management = screen();
        let back = button(management, 16, 16, 84, c"Back");
        label(management, 124, 30, 320, "Nearby planes");
        let summary = label(management, 24, 92, 432, "");
        let configure = button(management, 24, 182, 432, c"Set location and radius");
        let toggle = button(management, 24, 253, 432, c"Enable checks");
        let note = label(management, 24, 330, 432, "");
        let (pairing, cancel, qr, address) = pairing::setup_screen("Nearby planes");
        // The flight panel covers the weather portion only while a fresh match exists.
        let panel = dashboard_group(home, 0, 277, 480, 188);
        dashboard_style_home(panel, 0x000000, 0xfffaf2);
        let distance = dashboard_label(panel, 32, 5, 416, 20, 0xe25a42, false);
        let title = dashboard_label(panel, 32, 30, 416, 32, 0xfffaf2, false);
        let details = dashboard_label(panel, 32, 129, 416, 20, 0xfffaf2, false);
        let credit = dashboard_label(panel, 32, 161, 416, 14, 0xcbbcaf, false);
        set(credit, "OpenSky Network  |  Routes: adsbdb");
        let origin = dashboard_label(panel, 32, 72, 416, 20, 0xfffaf2, false);
        let destination = dashboard_label(panel, 32, 99, 416, 20, 0xfffaf2, false);
        let face = dashboard_label(face_slot, 0, 0, 436, 20, 0xffffff, false);
        dashboard_set_visible(panel, false);
        dashboard_set_visible(face, false);
        let model = Box::into_raw(Box::new(Flights {
            settings_subtitle: entry.subtitle,
            config: Config::load(),
            dashboard: lv_obj_get_screen(home),
            management,
            pairing,
            qr,
            address,
            summary,
            toggle_label: lv_obj_get_child(toggle, 0),
            note,
            panel,
            title,
            origin,
            destination,
            details,
            distance,
            face,
            session: None,
            online: false,
            ready: false,
            generation: 0,
            fetching: false,
            next: 0,
            quota_until: 0,
            planes: Vec::new(),
            routes: routes::Cache::default(),
            route_fetching: false,
            alert_history: None,
            rotation_started: 0,
            displayed: None,
        }));
        (*model).summary();
        for (target, cb) in [
            (entry.button, manage as Callback),
            (back, close),
            (configure, setup),
            (cancel, manage),
            (toggle, toggle_checks),
        ] {
            lv_obj_add_event_cb(target, cb, CLICKED, model.cast());
        }
        model
    }
}
fn model(e: Widget) -> *mut Flights {
    unsafe { lv_event_get_user_data(e).cast() }
}
unsafe extern "C" fn manage(e: Widget) {
    let ui = unsafe { &mut *model(e) };
    if let Some(session) = ui.session.take() {
        session.closed.store(true, Ordering::Release);
    }
    ui.summary();
    ui.connection_status();
    unsafe {
        lv_screen_load(ui.management);
    }
}
unsafe extern "C" fn close(e: Widget) {
    unsafe {
        lv_screen_load((*model(e)).dashboard);
    }
}
unsafe extern "C" fn toggle_checks(e: Widget) {
    let ui = unsafe { &mut *model(e) };
    let Some(mut config) = ui.config.clone() else {
        set(ui.note, "Set your location and radius first.");
        return;
    };
    config.enabled = !config.enabled;
    if let Err(message) = ui.save(config) {
        set(ui.note, message);
    }
}
unsafe extern "C" fn setup(e: Widget) {
    let raw = model(e);
    let ui = unsafe { &mut *raw };
    if !ui.online {
        set(ui.note, "Connect to Wi-Fi first.");
        return;
    }
    let page = settings::page(ui.config.as_ref());
    let session = pairing::start(
        page,
        "Flight settings saved. Return to Nearby planes on Mosaic to manage checks.",
        move |bytes, session| {
            unsafe {
                with_display(raw, |ui| {
                    if !session.active() || lv_screen_active() != ui.pairing {
                        return Err("Setup closed. Start again on Mosaic.");
                    }
                    let (config, action) = Config::from_form(bytes, ui.config.as_ref())?;
                    match action {
                        settings::Action::Preview => {
                            Ok(pairing::Submission::Preview(settings::page(Some(&config))))
                        }
                        settings::Action::Save => {
                            ui.save(config).map(|()| pairing::Submission::Saved)
                        }
                    }
                })
            }
            .unwrap_or(Err("Display busy. Try again."))
        },
    );
    let Some(session) = session else {
        set(ui.note, "Setup unavailable. Try again.");
        return;
    };
    unsafe {
        lv_qrcode_update(ui.qr, session.url.as_ptr(), session.url.len() as u32);
        set(ui.address, &session.url);
        ui.session = Some(session);
        lv_screen_load(ui.pairing);
    }
}

impl Flights {
    fn summary(&self) {
        if let Some(c) = &self.config {
            let state = if c.enabled { "On" } else { "Off" };
            set(
                self.settings_subtitle,
                &format!(
                    "{state}, {} km radius ({:.3}, {:.3})",
                    c.radius, c.location.lat, c.location.lon
                ),
            );
            set(
                self.summary,
                &format!(
                    "{state}  |  {} km  |  {:.5}, {:.5}\n{QUIET_INTERVAL_SECS} s when quiet  |  {NEARBY_INTERVAL_SECS} s with planes",
                    c.radius, c.location.lat, c.location.lon
                ),
            );
            set(
                self.toggle_label,
                if c.enabled {
                    "Disable checks"
                } else {
                    "Enable checks"
                },
            );
        } else {
            set(
                self.summary,
                "Off\nSet the coordinates where you use Mosaic.",
            );
            set(
                self.settings_subtitle,
                "Set the location and detection radius",
            );
        }
    }
    fn connection_status(&self) {
        if self.config.as_ref().is_some_and(|c| c.enabled) && !self.ready {
            set(
                self.note,
                if self.online {
                    "Waiting for the clock to sync."
                } else {
                    "Waiting for Wi-Fi."
                },
            );
        } else if self.config.as_ref().is_some_and(|c| c.enabled) && seconds() < self.quota_until {
            set(self.note, api::RATE_LIMIT_MESSAGE);
        }
    }
    fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.next = 0;
        self.planes.clear();
        self.render(0);
    }
    fn save(&mut self, config: Config) -> Result<(), &'static str> {
        config.save()?;
        let enabled = config.enabled;
        self.config = Some(config);
        self.invalidate();
        self.summary();
        set(
            self.note,
            if enabled {
                "Waiting for the next check."
            } else {
                "Checks are off."
            },
        );
        self.connection_status();
        Ok(())
    }
    fn render(&mut self, now: i64) {
        let index = if self.planes.is_empty() {
            None
        } else {
            Some(((now - self.rotation_started).max(0) as usize / 4) % self.planes.len())
        };
        if self.displayed == index {
            return;
        }
        self.displayed = index;
        if let Some(i) = index {
            let plane = &self.planes[i];
            let heading = if self.planes.len() == 1 {
                format!("Nearby plane  |  {:.1} km", plane.distance)
            } else {
                format!(
                    "Plane {} of {}  |  {:.1} km",
                    i + 1,
                    self.planes.len(),
                    plane.distance
                )
            };
            set(self.distance, &heading);
            set(self.title, plane.identifier());
            set(self.details, &plane.details());
            self.show_route(plane);
        }
        unsafe {
            dashboard_set_visible(self.panel, index.is_some());
            dashboard_set_visible(self.face, index.is_some());
        }
    }

    fn show_route(&self, plane: &Plane) {
        let callsign = plane.callsign.as_deref().filter(|s| routes::eligible(s));
        let cached = callsign.and_then(|s| self.routes.get(s));
        let id = plane.identifier();
        let km = plane.distance;
        if let Some(route) = cached.and_then(|e| e.route.as_ref()) {
            set(self.origin, &route.origin_label());
            set(self.destination, &route.destination_label());
            set(
                self.face,
                &format!("{id}  |  {km:.1} km\n{}", route.short()),
            );
        } else {
            let pending =
                callsign.is_some() && cached.is_none() && self.routes.next_request <= seconds() + 2;
            set(
                self.origin,
                if pending {
                    "Checking route..."
                } else {
                    "Route unavailable"
                },
            );
            set(self.destination, "");
            set(self.face, &format!("{id}  |  {km:.1} km"));
        }
    }

    fn check_routes(&mut self, now: i64) {
        if self.route_fetching || now < self.routes.next_request {
            return;
        }
        let next = self
            .planes
            .iter()
            .filter_map(|p| p.callsign.as_deref())
            .find(|s| routes::eligible(s) && self.routes.get(s).is_none());
        if let Some(callsign) = next {
            let job = RouteFetch {
                callsign: callsign.into(),
                ui: self,
            };
            self.route_fetching = spawn(c"plane_route", job, fetch_route);
            if !self.route_fetching {
                self.routes.next_request = now + 5;
            }
        }
    }
    pub(crate) fn tick(&mut self, online: bool, clock_ready: bool) {
        let ready = online && clock_ready;
        let connection_changed = self.online != online || self.ready != ready;
        self.online = online;
        if let Some(s) = &self.session
            && (!s.active() || !online)
        {
            let completed = s.closed.swap(true, Ordering::AcqRel);
            self.session = None;
            if !completed {
                set(self.note, "Setup expired. Open it again to continue.");
            }
            self.summary();
            unsafe {
                lv_screen_load(self.management);
            }
        }
        if self.ready != ready {
            self.invalidate();
            self.ready = ready;
        }
        if !self.config.as_ref().is_some_and(|c| c.enabled) {
            return;
        }
        if !ready {
            if connection_changed {
                self.connection_status();
            }
            return;
        }
        let now = seconds();
        let utc = api::utc();
        let count = self.planes.len();
        self.planes.retain(|p| p.expires > utc);
        let route_expired = self.routes.expire(now);
        if (count != self.planes.len() || route_expired) && !self.planes.is_empty() {
            self.displayed = None;
        }
        self.render(now);
        self.check_routes(now);
        if now >= self.next.max(self.quota_until) && !self.fetching {
            let config = self.config.as_ref().unwrap().clone();
            let job = Fetch {
                config,
                generation: self.generation,
                ui: self,
            };
            self.fetching = spawn(c"nearby_planes", job, fetch);
            if !self.fetching {
                self.next = now + 90;
                set(self.note, "Could not start check. Retrying.");
            }
        }
    }
}

struct RouteFetch {
    callsign: alloc::string::String,
    ui: *mut Flights,
}

extern "C" fn fetch_route(arg: Widget) {
    {
        let job = unsafe { Box::from_raw(arg.cast::<RouteFetch>()) };
        let result = routes::lookup(&job.callsign);
        unsafe {
            with_display(job.ui, |ui| {
                ui.route_fetching = false;
                ui.routes.remember(job.callsign, result, seconds());
                if let Some(plane) = ui.displayed.and_then(|i| ui.planes.get(i))
                    && plane.expires > api::utc()
                {
                    ui.show_route(plane);
                }
            });
        }
    }
    unsafe { vTaskDelete(ptr::null_mut()) };
}

struct Fetch {
    config: Config,
    generation: u32,
    ui: *mut Flights,
}

impl Fetch {
    fn announce(&self, history: Option<History>, planes: Vec<Plane>) -> History {
        let now = api::utc();
        let mut history = history.unwrap_or_else(|| History::load(now));
        history.expire(now);
        for plane in planes {
            if history.was_announced(&plane.icao24, plane.callsign.as_deref(), now) {
                continue;
            }
            let played = crate::audio::play_flight_alert(|| unsafe {
                with_display(self.ui, |ui| {
                    ui.generation == self.generation && plane.expires > api::utc()
                }) == Some(true)
            });
            if played {
                history.record(plane.icao24, plane.callsign, now);
            }
        }
        history.save(now);
        history
    }
}

extern "C" fn fetch(arg: Widget) {
    {
        let job = unsafe { Box::from_raw(arg.cast::<Fetch>()) };
        let result = api::fetch(&job.config);
        unsafe {
            let mut alerts = None;
            with_display(job.ui, |ui| {
                let now = seconds();
                if let Err(error) = &result
                    && error.status == Some(429)
                {
                    ui.quota_until = now + error.retry_secs;
                    if ui.config.as_ref().is_some_and(|c| c.enabled) {
                        set(ui.note, api::RATE_LIMIT_MESSAGE);
                    }
                }
                if ui.generation != job.generation {
                    return;
                }
                match result {
                    Ok(mut planes) => {
                        let utc = api::utc();
                        planes.retain(|p| p.expires > utc);
                        let (interval, status) = if planes.is_empty() {
                            (QUIET_INTERVAL_SECS, "No planes nearby at the last check.")
                        } else {
                            (NEARBY_INTERVAL_SECS, "Nearby planes found.")
                        };
                        set(ui.note, status);
                        if ui.planes.is_empty() {
                            ui.rotation_started = now;
                        }
                        ui.planes = planes;
                        if !ui.planes.is_empty() {
                            ui.displayed = None;
                            alerts = Some((ui.alert_history.take(), ui.planes.clone()));
                        }
                        ui.next = now + interval;
                    }
                    Err(error) => {
                        ui.planes.clear();
                        set(ui.note, error.message);
                        ui.next = now + error.retry_secs;
                    }
                }
                ui.render(now);
            });
            // Keep the fetch in flight until playback and persistence finish. Neither holds LVGL.
            let history = alerts.map(|(history, planes)| job.announce(history, planes));
            with_display(job.ui, |ui| {
                if history.is_some() {
                    ui.alert_history = history;
                }
                ui.fetching = false;
            });
        }
    }
    unsafe {
        vTaskDelete(ptr::null_mut());
    }
}
