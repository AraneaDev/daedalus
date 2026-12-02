use crate::AppEvent;
use winit::{event_loop::EventLoopProxy, window::Theme};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedValue, Value},
};

const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";

pub(crate) fn watch_system_theme(events: EventLoopProxy<AppEvent>) {
    std::thread::spawn(move || {
        if let Err(error) = monitor(events) {
            tracing::debug!(%error, "System theme portal unavailable");
        }
    });
}

fn monitor(events: EventLoopProxy<AppEvent>) -> zbus::Result<()> {
    let connection = Connection::session()?;
    let portal = Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    let changes =
        portal.receive_signal_with_args("SettingChanged", &[(0, APPEARANCE), (1, COLOR_SCHEME)])?;
    let key = (APPEARANCE, COLOR_SCHEME);
    if let Ok(value) = portal
        .call::<_, _, OwnedValue>("ReadOne", &key)
        .or_else(|_| portal.call::<_, _, OwnedValue>("Read", &key))
        && events
            .send_event(AppEvent::SystemTheme(color_scheme(&value)))
            .is_err()
    {
        return Ok(());
    }
    for message in changes {
        if let Ok((_, _, value)) = message.body().deserialize::<(&str, &str, OwnedValue)>()
            && events
                .send_event(AppEvent::SystemTheme(color_scheme(&value)))
                .is_err()
        {
            break;
        }
    }
    Ok(())
}

fn color_scheme(value: &Value<'_>) -> Option<Theme> {
    // Older portals return an extra variant layer from Read.
    match value {
        Value::U32(1) => Some(Theme::Dark),
        Value::U32(2) => Some(Theme::Light),
        Value::Value(inner) => color_scheme(inner),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_current_and_legacy_portal_colors() {
        assert_eq!(color_scheme(&Value::U32(1)), Some(Theme::Dark));
        assert_eq!(
            color_scheme(&Value::Value(Box::new(Value::U32(2)))),
            Some(Theme::Light)
        );
        assert_eq!(color_scheme(&Value::U32(0)), None);
        assert_eq!(color_scheme(&Value::U32(9)), None);
    }
}
