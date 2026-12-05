use crate::AppEvent;
use futures_lite::StreamExt;
use winit::{event_loop::EventLoopProxy, window::Theme};
use zbus::{AsyncDrop, Connection, OwnedVariant, Proxy, Variant};

const APPEARANCE: &str = "org.freedesktop.appearance";
const COLOR_SCHEME: &str = "color-scheme";

pub(crate) fn watch_system_theme(events: EventLoopProxy<AppEvent>) {
    std::thread::spawn(move || {
        if let Err(error) = zbus::block_on(monitor(events)) {
            tracing::debug!(%error, "System theme portal unavailable");
        }
    });
}

async fn monitor(events: EventLoopProxy<AppEvent>) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    let portal = Proxy::new(
        &connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await?;
    let mut changes = portal
        .receive_signal_with_args("SettingChanged", &[(0, APPEARANCE), (1, COLOR_SCHEME)])
        .await?;
    let key = (APPEARANCE, COLOR_SCHEME);
    let initial_value = match portal.call::<_, _, OwnedVariant>("ReadOne", &key).await {
        Ok(value) => Ok(value),
        Err(_) => portal.call("Read", &key).await,
    };
    if let Ok(value) = initial_value
        && events
            .send_event(AppEvent::SystemTheme(color_scheme(&value)))
            .is_err()
    {
        changes.async_drop().await;
        return Ok(());
    }
    while let Some(message) = changes.next().await {
        if let Ok((_, _, value)) = message.body().deserialize::<(&str, &str, OwnedVariant)>()
            && events
                .send_event(AppEvent::SystemTheme(color_scheme(&value)))
                .is_err()
        {
            break;
        }
    }
    changes.async_drop().await;
    Ok(())
}

fn color_scheme(value: &Variant<'_>) -> Option<Theme> {
    // Older portals return an extra variant layer from Read.
    match value {
        Variant::U32(1) => Some(Theme::Dark),
        Variant::U32(2) => Some(Theme::Light),
        Variant::Variant(inner) => color_scheme(inner),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_current_and_legacy_portal_colors() {
        assert_eq!(color_scheme(&Variant::U32(1)), Some(Theme::Dark));
        assert_eq!(
            color_scheme(&Variant::Variant(Box::new(Variant::U32(2)))),
            Some(Theme::Light)
        );
        assert_eq!(color_scheme(&Variant::U32(0)), None);
        assert_eq!(color_scheme(&Variant::U32(9)), None);
    }
}
