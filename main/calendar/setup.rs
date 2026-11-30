use super::{Feed, download, ui::Calendar};
use crate::device::with_display;
use crate::pairing::{self, Session, decode};
use alloc::{format, sync::Arc};
use chrono::NaiveDate;
const PAGE_HEADER: &str = r#"<!doctype html><html lang="en"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Add calendar to Mosaic</title>
<style>body{font:18px system-ui;max-width:28rem;margin:3rem auto;padding:0 1rem}label,input{display:block}input,button{font:inherit;padding:.65rem;box-sizing:border-box}input{width:100%;margin:.3rem 0 1rem}</style>
<h1>Add calendar to Mosaic</h1>"#;
const FORM: &str = r#"<form method="post" autocomplete="off">
<label>Calendar name<input name="name" maxlength="24" required placeholder="Personal"></label>
<label>Google Calendar iCal address<input name="url" type="password" maxlength="768" required spellcheck="false" autocapitalize="none" aria-describedby="hint"></label>
<p id="hint">Use the secret address for a private calendar or the public address for a calendar already shared publicly.</p>
<button>Add calendar</button></form>"#;

pub(super) fn start(ui: *mut Calendar, day: NaiveDate) -> Option<Arc<Session>> {
    pairing::start(
        format!("{PAGE_HEADER}{FORM}"),
        "Calendar connected. You can close this page and return to Mosaic.",
        move |body, session| {
            let feed = form(body)?;
            let agenda = download(&feed, day)?;
            unsafe {
                with_display(ui, |ui| {
                    if !session.active() {
                        return Err("Setup closed. Start again on Mosaic.");
                    }
                    ui.connect(feed, day, agenda)
                        .map(|()| pairing::Submission::Saved)
                })
            }
            .unwrap_or(Err("Display busy. Try again."))
        },
    )
}
fn form(data: &[u8]) -> Result<Feed, &'static str> {
    const INVALID_FORM: &str =
        "Could not read the submitted form. Enter the name and paste the iCal address again.";
    let (mut name, mut url) = (None, None);
    for field in core::str::from_utf8(data)
        .map_err(|_| INVALID_FORM)?
        .split('&')
    {
        let (key, v) = field.split_once('=').ok_or(INVALID_FORM)?;
        match key {
            "name" if name.is_none() => name = Some(decode(v).ok_or(INVALID_FORM)?),
            "url" if url.is_none() => url = Some(decode(v).ok_or(INVALID_FORM)?),
            _ => return Err(INVALID_FORM),
        }
    }
    Feed::new(
        name.as_deref().unwrap_or_default(),
        url.as_deref().unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decodes_the_calendar_name_and_address_from_the_phone_form() {
        let f = form(b"name=My+calendar&url=https%3A%2F%2Fcalendar.google.com%2Fcalendar%2Fical%2Fuser%2540gmail.com%2Fprivate-abc%2Fbasic.ics").unwrap();
        assert_eq!(f.name, "My calendar");
        assert!(f.url.contains("user%40gmail.com/private-abc/"));
    }

    #[test]
    fn accepts_google_ical_feeds_and_distinguishes_form_errors() {
        let valid =
            "https://calendar.google.com/calendar/ical/me%40gmail.com/private-abc/basic.ics";
        assert!(Feed::new("Personal", valid).is_ok());
        let public = valid.replace("private-abc", "public");
        assert_eq!(Feed::new("Shared", &public).unwrap().url, public);
        assert_ne!(Feed::new(" ", valid).err(), Feed::new("Personal", "").err());
        for url in [
            valid.replace("private-abc", "private-"),
            valid.replace("private-abc", "public-other"),
            valid.replace("https:", "http:"),
            valid.replace(".com/", ".com.example/"),
            valid.replace("basic.ics", "basic.ics?next=x"),
        ] {
            assert!(Feed::new("Personal", &url).is_err());
        }
    }
}
