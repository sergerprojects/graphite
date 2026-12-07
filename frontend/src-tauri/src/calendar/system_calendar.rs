//! Read-only access to the user's selected macOS calendar. macOS owns account sign-in.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize, Serialize)]
pub struct CalendarChoice {
    pub id: String,
    pub name: String,
    pub account: String,
}

#[cfg(target_os = "macos")]
mod apple {
    use super::*;
    use std::ffi::{c_char, c_void, CStr, CString};
    use tokio::sync::oneshot;

    extern "C" {
        fn graphite_calendar_request_access(
            context: *mut c_void,
            callback: extern "C" fn(*mut c_void, bool),
        );
        fn graphite_calendar_list() -> *mut c_char;
        fn graphite_calendar_events(id: *const c_char, from: f64, until: f64) -> *mut c_char;
        fn graphite_calendar_free(value: *mut c_char);
    }

    extern "C" fn complete_access(context: *mut c_void, granted: bool) {
        // EventKit invokes the callback once. The returned box owns the sender again.
        let sender = unsafe { Box::from_raw(context.cast::<oneshot::Sender<bool>>()) };
        let _ = sender.send(granted);
    }

    pub(super) async fn request_access() -> Result<(), String> {
        let (sender, receiver) = oneshot::channel::<bool>();
        let context = Box::into_raw(Box::new(sender)).cast();
        // EventKit keeps the completion active until macOS answers the permission prompt.
        unsafe { graphite_calendar_request_access(context, complete_access) };
        if receiver.await.unwrap_or(false) {
            Ok(())
        } else {
            Err("Allow Graphite under System Settings → Privacy & Security → Calendars, then try again.".into())
        }
    }

    fn decode<T: serde::de::DeserializeOwned>(result: *mut c_char) -> Result<T, String> {
        if result.is_null() {
            return Err("Graphite could not read Apple Calendar. Check calendar permission in System Settings.".into());
        }
        // The native bridge allocates a null-terminated UTF-8 JSON string. Always return it.
        let decoded = unsafe { serde_json::from_slice(CStr::from_ptr(result).to_bytes()) };
        unsafe { graphite_calendar_free(result) };
        decoded.map_err(|_| "Graphite could not read the Apple Calendar response.".into())
    }

    pub(super) fn calendars() -> Result<Vec<CalendarChoice>, String> {
        decode(unsafe { graphite_calendar_list() })
    }

    pub(super) fn events(id: &str, min: DateTime<Utc>, max: DateTime<Utc>) -> Result<Vec<Value>, String> {
        let id = CString::new(id).map_err(|_| "That Apple Calendar is unavailable.")?;
        let result = unsafe {
            graphite_calendar_events(
                id.as_ptr(),
                min.timestamp_millis() as f64 / 1000.0,
                max.timestamp_millis() as f64 / 1000.0,
            )
        };
        let payload: Value = decode(result)?;
        if payload["calendar_missing"] == true {
            return Err("This Apple Calendar is unavailable. Choose a calendar again in Settings.".into());
        }
        serde_json::from_value(payload).map_err(|_| "Graphite could not read the events from Apple Calendar.".into())
    }
}

pub(super) async fn list_calendars() -> Result<Vec<CalendarChoice>, String> {
    #[cfg(target_os = "macos")]
    {
        apple::request_access().await?;
        return tokio::task::spawn_blocking(apple::calendars)
            .await.map_err(|_| "Could not read Apple Calendar.")?;
    }
    #[cfg(not(target_os = "macos"))]
    Err("Apple Calendar is available only on macOS.".into())
}

pub(super) async fn list_events(id: &str, min: DateTime<Utc>, max: DateTime<Utc>) -> anyhow::Result<Vec<Value>> {
    #[cfg(target_os = "macos")]
    {
        let id = id.to_owned();
        return tokio::task::spawn_blocking(move || apple::events(&id, min, max))
            .await?.map_err(anyhow::Error::msg);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (id, min, max);
        anyhow::bail!("Apple Calendar is available only on macOS.")
    }
}
