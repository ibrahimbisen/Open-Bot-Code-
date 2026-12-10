use crate::Connectors;
use crate::effects::Decoder;
use crate::error::ConnError;
use serde_json::Value;

pub async fn post(connectors: &Connectors, server_id: &str, capability: &'static str, path: &'static str, body: Value, decode: Decoder) -> Result<Value, ConnError> {
    let effects = connectors.effects();
    if !effects.remote_supports(server_id.to_owned(), capability).await {
        return Err(ConnError::text("error.team.connectorsUnsupported"));
    }
    effects.remote_post(server_id.to_owned(), path, body, decode).await
}
