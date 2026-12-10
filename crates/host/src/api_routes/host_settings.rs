//! The host settings of `TeamApiAdmin` (`route-host-timezone.ts`, `route-host-personality.ts`,
//! `route-host-turn-limits.ts`, `route-host-voice-model.ts`, `route-host-signal-home.ts`): a settings route and an
//! update route each, over the app's host settings ([`TeamApiHostSettings`]).
use std::sync::Arc;

use codebot_team::error::HttpError;
use codebot_team::host::require_admin;
use serde_json::Value;

use super::{RouteAnswer, RouteRequest, ServiceFailure};
use crate::ports::BoxFuture;
use crate::texts::text;

/// One host setting of `TeamApiAdmin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostSetting {
    /// `admin.timezone` (`ServerTimezonePreferenceStore`).
    Timezone,
    /// `admin.personality` (`ServerPersonalityPreferenceStore`).
    Personality,
    /// `admin.turnLimits` (`HostTurnLimitsPreferenceStore`).
    TurnLimits,
    /// `admin.voiceModel` (`HostVoiceModelService`).
    VoiceModel,
    /// `admin.signalHome` (`HostSignalHomeService`).
    SignalHome,
}

/// How the route of a setting reads, checks and refuses.
struct Route {
    setting: HostSetting,
    capability: &'static str,
    settings: &'static str,
    update: &'static str,
    unsupported: &'static str,
    /// The settings route is open to every member; the update route checks the role after reading the body.
    members_read: bool,
    /// The text of a refused update when TS answers a fixed text (`None`: the parser's message, else this key).
    refused: Refused,
    /// The update input is this field of the body (`None`: the whole body).
    field: Option<&'static str>,
}

#[derive(Clone, Copy)]
enum Refused {
    /// `error.message`, else the text of this key.
    MessageOr(&'static str),
    /// Always the text of this key.
    Fixed(&'static str),
}

const ROUTES: [Route; 5] = [
    Route {
        setting: HostSetting::Timezone,
        capability: "host-timezone-v1",
        settings: "/v1/admin/host/timezone",
        update: "/v1/admin/host/timezone/update",
        unsupported: "error.team.hostTimezoneUnsupported",
        members_read: false,
        refused: Refused::MessageOr("error.host.timezoneInvalid"),
        field: Some("timezone"),
    },
    Route {
        setting: HostSetting::Personality,
        capability: "host-personality-v1",
        settings: "/v1/host/personality",
        update: "/v1/admin/host/personality/update",
        unsupported: "error.team.hostPersonalityUnsupported",
        members_read: true,
        refused: Refused::MessageOr("error.host.personalityInvalid"),
        field: None,
    },
    Route {
        setting: HostSetting::TurnLimits,
        capability: "host-turn-limits-v1",
        settings: "/v1/admin/host/turn-limits",
        update: "/v1/admin/host/turn-limits/update",
        unsupported: "error.team.hostTurnLimitsUnsupported",
        members_read: false,
        refused: Refused::Fixed("error.host.turnLimitInvalid"),
        field: None,
    },
    Route {
        setting: HostSetting::VoiceModel,
        capability: "host-voice-model-v1",
        settings: "/v1/admin/host/voice-model",
        update: "/v1/admin/host/voice-model/change",
        unsupported: "error.team.hostVoiceModelUnsupported",
        members_read: false,
        refused: Refused::Fixed("error.team.requestFailed"),
        field: None,
    },
    Route {
        setting: HostSetting::SignalHome,
        capability: "host-signal-home-v1",
        settings: "/v1/admin/host/signal-home",
        update: "/v1/admin/host/signal-home/update",
        unsupported: "error.team.hostSignalHomeUnsupported",
        members_read: true,
        refused: Refused::Fixed("error.host.signalHomeUnknown"),
        field: Some("home"),
    },
];

/// The host settings of the app. `set` gets the input of the route (the body, or its field) and parses it with the
/// app's parser: a refused input is [`ServiceFailure::Input`].
pub trait TeamApiHostSettings: Send + Sync {
    /// The app has this setting (`admin?.timezone`, ...).
    fn has(&self, setting: HostSetting) -> bool;
    /// `get()` / `snapshot()`.
    fn get(&self, setting: HostSetting) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
    /// `set(parse(input))` / `change(parse(input))`; `None` is `undefined` (a missing field). `SignalHomeUnknownError`
    /// is an `Input` failure.
    fn set(&self, setting: HostSetting, input: Option<Value>) -> BoxFuture<'_, Result<Value, ServiceFailure>>;
}

/// The capabilities of the settings the app has.
pub fn capabilities(settings: &dyn TeamApiHostSettings) -> Vec<&'static str> {
    ROUTES.iter().filter(|route| settings.has(route.setting)).map(|route| route.capability).collect()
}

/// The routes of the five settings, in the order of `#handle`.
pub async fn route_host_settings(
    request: &RouteRequest<'_>,
    settings: Option<&Arc<dyn TeamApiHostSettings>>,
) -> Result<Option<RouteAnswer>, HttpError> {
    if request.method != "POST" {
        return Ok(None);
    }
    let Some(route) = ROUTES.iter().find(|route| request.path == route.settings || request.path == route.update)
    else {
        return Ok(None);
    };
    let Some(settings) = settings.filter(|settings| settings.has(route.setting) && request.has(route.capability))
    else {
        return Err(HttpError::new(400, text(route.unsupported)));
    };
    if !route.members_read {
        require_admin(request.member)?;
    }
    let body = request.body()?;
    if request.path == route.settings {
        let value = settings.get(route.setting).await.map_err(ServiceFailure::into_http_unhandled)?;
        return Ok(Some(RouteAnswer::Json(200, value)));
    }
    if route.members_read {
        require_admin(request.member)?;
    }
    let input = match route.field {
        Some(field) => body.get(field).cloned(),
        None => Some(Value::Object(body)),
    };
    match settings.set(route.setting, input).await {
        Ok(value) => Ok(Some(RouteAnswer::Json(200, value))),
        Err(ServiceFailure::Input(message)) => Err(HttpError::new(
            400,
            match route.refused {
                Refused::MessageOr(key) if message.is_empty() => text(key),
                Refused::MessageOr(_) => message,
                Refused::Fixed(key) => text(key),
            },
        )),
        Err(failure) => Err(failure.into_http_unhandled()),
    }
}
