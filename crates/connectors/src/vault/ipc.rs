use super::inputs::{decode_save_input, decode_secret_request};
use super::service::VAULT_CSV_LIMIT;
use crate::Connectors;
use crate::effects::FileChoice;
use crate::error::ConnError;
use crate::ipc::{on, on_routed, string_payload};
use codebot_bridge::server::Registry;
use serde_json::Value;
use std::sync::Arc;

async fn read_csv(connectors: &Connectors, limit: u64) -> Result<Option<String>, ConnError> {
    let choice = FileChoice {
        title: crate::text::text("dialog.chooseVaultCsv"),
        filter_name: crate::text::text("dialog.filter.csv"),
        extensions: vec!["csv".to_owned()],
    };
    let Some(path) = connectors.effects().choose_file(choice).await? else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let info = std::fs::metadata(&path).map_err(|error| ConnError::io(&error, "stat", Some(&path)))?;
        if !info.is_file() {
            return Err(ConnError::text("error.vault.csvInvalid"));
        }
        if info.len() > limit {
            return Err(ConnError::text("error.vault.csvTooLarge"));
        }
        let bytes = std::fs::read(&path).map_err(|error| ConnError::io(&error, "open", Some(&path)))?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    })
    .await
    .map_err(|error| ConnError::new(error.to_string()))?
}

async fn import_csv(connectors: Arc<Connectors>) -> Result<Value, ConnError> {
    match read_csv(&connectors, VAULT_CSV_LIMIT).await? {
        None => Ok(Value::Null),
        Some(csv) => connectors.vault().import_csv(csv).await,
    }
}

async fn save(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let input = decode_save_input(&payload)?;
    connectors.vault().save(input).await
}

async fn delete(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let id = string_payload(&payload, "id", 64)?;
    connectors.vault().delete(id).await
}

async fn reveal(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let request = decode_secret_request(&payload)?;
    connectors.vault().reveal(&request).map(Value::String)
}

async fn copy(connectors: Arc<Connectors>, payload: Value) -> Result<Value, ConnError> {
    let request = decode_secret_request(&payload)?;
    let secret = connectors.vault().reveal(&request)?;
    connectors.effects().write_clipboard(secret).await?;
    Ok(Value::Null)
}

async fn remote_import_csv(connectors: Arc<Connectors>, server: String) -> Result<Value, ConnError> {
    if !crate::remote::supports(&connectors, &server, super::remote::VAULT_IMPORT_CAPABILITY).await {
        return Err(ConnError::text("error.team.vaultUnsupported"));
    }
    match read_csv(&connectors, (super::remote::VAULT_IMPORT_CSV_LIMIT * 4) as u64).await? {
        None => Ok(Value::Null),
        Some(csv) => super::remote::import_csv(&connectors, &server, csv).await,
    }
}

async fn remote_reveal(connectors: Arc<Connectors>, server: String, payload: Value) -> Result<Value, ConnError> {
    let request = decode_secret_request(&payload)?;
    super::remote::reveal(&connectors, &server, &request).await.map(Value::String)
}

async fn remote_copy(connectors: Arc<Connectors>, server: String, payload: Value) -> Result<Value, ConnError> {
    let request = decode_secret_request(&payload)?;
    let secret = super::remote::reveal(&connectors, &server, &request).await?;
    connectors.effects().write_clipboard(secret).await?;
    Ok(Value::Null)
}

pub fn register(registry: &mut Registry, connectors: &Arc<Connectors>) {
    on(registry, connectors, "vault:list", |connectors, _| async move { Ok(connectors.vault().reload().await) });
    on(registry, connectors, "vault:save", save);
    on(registry, connectors, "vault:delete", delete);
    on(registry, connectors, "vault:reveal", reveal);
    on(registry, connectors, "vault:copy", copy);
    on(registry, connectors, "vault:import-csv", |connectors, _| import_csv(connectors));
    on(registry, connectors, "vault:reset", |connectors, _| async move { connectors.vault().reset().await });
    on(registry, connectors, "vault:codes", |connectors, _| async move { Ok(connectors.vault().codes()) });
    on_routed(
        registry,
        connectors,
        "vault:host-list",
        |connectors, _| async move { Ok(connectors.vault().reload().await) },
        |connectors, server, _| async move { super::remote::list(&connectors, &server).await },
    );
    on_routed(registry, connectors, "vault:host-save", save, |connectors, server, payload| async move {
        let input = decode_save_input(&payload)?;
        super::remote::save(&connectors, &server, &input).await
    });
    on_routed(registry, connectors, "vault:host-delete", delete, |connectors, server, payload| async move {
        let id = string_payload(&payload, "id", 64)?;
        super::remote::delete(&connectors, &server, &id).await
    });
    on_routed(registry, connectors, "vault:host-reveal", reveal, remote_reveal);
    on_routed(registry, connectors, "vault:host-copy", copy, remote_copy);
    on_routed(
        registry,
        connectors,
        "vault:host-reset",
        |connectors, _| async move { connectors.vault().reset().await },
        |connectors, server, _| async move { super::remote::reset(&connectors, &server).await },
    );
    on_routed(
        registry,
        connectors,
        "vault:host-codes",
        |connectors, _| async move { Ok(connectors.vault().codes()) },
        |connectors, server, _| async move { super::remote::codes(&connectors, &server).await },
    );
    on_routed(registry, connectors, "vault:host-import-csv", |connectors, _| import_csv(connectors), |connectors, server, _| remote_import_csv(connectors, server));
}
