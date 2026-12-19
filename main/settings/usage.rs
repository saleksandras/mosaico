use super::*;
use crate::usage::{self as meter, Totals};

fn money(nanos: u64, count: u32) -> String {
    if count == 0 {
        return "--".into();
    }
    let unit = 100_000 * u64::from(count);
    let rounded = nanos.saturating_add(unit / 2) / unit;
    if rounded == 0 && nanos != 0 {
        return "<$0.0001".into();
    }
    format!("${}.{:04}", rounded / 10000, rounded % 10000)
}

struct Period {
    cost: Widget,
    questions: Widget,
    average: Widget,
}

impl Period {
    unsafe fn create(page: Widget, y: i32, title: &str, fill: u32) -> Self {
        unsafe {
            let card = lv_obj_create(page);
            lv_obj_remove_style_all(card);
            lv_obj_remove_flag(card, SCROLLABLE);
            lv_obj_set_pos(card, 20, y);
            lv_obj_set_size(card, 440, 145);
            surface(card, fill, 12);
            set(dashboard_label(card, 16, 20, 148, 20, INK, false), title);
            set(
                dashboard_label(card, 16, 79, 160, 14, MUTED, false),
                "Questions",
            );
            set(
                dashboard_label(card, 180, 79, 240, 14, MUTED, true),
                "Average per question",
            );
            Self {
                cost: dashboard_label(card, 166, 12, 254, 32, ACCENT, true),
                questions: dashboard_label(card, 16, 102, 160, 20, INK, false),
                average: dashboard_label(card, 180, 102, 240, 20, INK, true),
            }
        }
    }

    fn show(&self, totals: Option<Totals>) {
        if let Some(t) = totals {
            set(self.cost, &money(t.nanos, 1));
            set(self.questions, &format!("{}", t.questions));
            set(self.average, &money(t.nanos, t.questions));
        } else {
            for field in [self.cost, self.questions, self.average] {
                set(field, "--");
            }
        }
    }
}

pub(crate) struct Page {
    today: Period,
    month: Period,
    note: Widget,
    subtitle: Widget,
    date: Option<i32>,
}

impl Page {
    pub(crate) fn refresh(&mut self, date: Option<i32>) {
        if !meter::CHANGED.swap(false, Ordering::Acquire) && self.date == date {
            return;
        }
        self.date = date;
        let ledger = date.and_then(meter::snapshot);
        self.today.show(ledger.as_ref().map(|l| l.today));
        self.month.show(ledger.as_ref().map(|l| l.month));
        if let Some(l) = ledger {
            set(self.subtitle, &format!("{} today", money(l.today.nanos, 1)));
            set(
                self.note,
                if meter::INCOMPLETE.load(Ordering::Relaxed) {
                    "Some usage could not be recorded."
                } else {
                    "Voice and text replies on this device"
                },
            );
        } else {
            let status = if date.is_none() {
                "Waiting for clock sync"
            } else {
                "Usage unavailable"
            };
            set(self.subtitle, status);
            set(self.note, status);
        }
    }
}

unsafe extern "C" fn navigate(event: Widget) {
    unsafe { lv_screen_load(lv_event_get_user_data(event)) };
}

pub(super) unsafe fn install(row: Row) -> Page {
    unsafe extern "C" {
        fn lv_obj_get_screen(obj: Widget) -> Widget;
    }
    unsafe {
        let page = screen();
        dashboard_style_home(page, PAPER, INK);
        let back = action_button(page, 20, 16, 98, c"Back", false);
        lv_obj_add_event_cb(back, navigate, CLICKED, lv_obj_get_screen(row.button));
        lv_obj_add_event_cb(row.button, navigate, CLICKED, page);
        set(
            dashboard_label(page, 142, 21, 310, 32, INK, false),
            "AI usage",
        );
        set(
            dashboard_label(page, 24, 78, 432, 14, MUTED, false),
            "Estimated cost in USD",
        );
        let mut view = Page {
            today: Period::create(page, 106, "Today", TINT),
            month: Period::create(page, 264, "This month", SURFACE),
            note: dashboard_label(page, 24, 430, 432, 14, MUTED, false),
            subtitle: row.subtitle,
            date: Some(0),
        };
        view.refresh(crate::dashboard::local_date());
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounds_only_for_display_and_handles_empty_periods() {
        assert_eq!(money(0, 0), "--");
        assert_eq!(money(0, 1), "$0.0000");
        assert_eq!(money(1, 1), "<$0.0001");
        assert_eq!(money(4_500_200, 2), "$0.0023");
        assert_eq!(money(1_999_999_999, 1), "$2.0000");
    }
}
