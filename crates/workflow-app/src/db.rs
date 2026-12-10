//! The app database (`codebot.db`) as these channels use it: the one `MainDb` of the process, opened on first use with
//! the app data folder, and the row readers of `src/backend/database/database-rows.ts`.
use crate::fail::{Failure, Outcome};
use codebot_db::endpoints::MainDb;
use codebot_db::store::CodeBotDb;
use rusqlite::types::Value as Sql;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct Database {
    main: Arc<MainDb>,
    user_data: PathBuf,
    app_version: Option<String>,
}

impl Database {
    pub fn new(main: Arc<MainDb>, user_data: PathBuf, app_version: Option<String>) -> Self {
        Self { main, user_data, app_version }
    }

    pub fn main(&self) -> &Arc<MainDb> {
        &self.main
    }

    pub fn user_data(&self) -> &PathBuf {
        &self.user_data
    }

    /// Opens the database when no part of the app has opened it yet (`db:init` with this app data folder).
    pub fn open(&self) -> Outcome<()> {
        if self.main.with_db(|_| ()).is_some() {
            return Ok(());
        }
        let mut init = json!({ "userData": self.user_data.to_string_lossy() });
        if let Some(version) = &self.app_version {
            init["appVersion"] = json!(version);
        }
        self.main.call("db:init", &init).map(|_| ()).map_err(|error| Failure::text(error.message))
    }

    /// Runs `work` on the open connection (one writer: the connection is held for the whole closure).
    pub fn run<T>(&self, work: impl FnOnce(&CodeBotDb) -> Outcome<T>) -> Outcome<T> {
        self.open()?;
        self.main.with_db(work).unwrap_or_else(|| Err(Failure::text("The database is not open.")))
    }

    /// Every row of `sql` as a JSON object (column name to value).
    pub fn all(&self, sql: &str, args: Vec<Sql>) -> Outcome<Vec<Value>> {
        self.run(|db| codebot_db::area_sql::query(db.connection(), sql, args).map_err(Failure::from))
    }

    /// The first row of `sql`, if any.
    pub fn get(&self, sql: &str, args: Vec<Sql>) -> Outcome<Option<Value>> {
        Ok(self.all(sql, args)?.into_iter().next())
    }
}

pub fn text(value: &str) -> Sql {
    Sql::Text(value.to_owned())
}

/// `requiredStringColumn`.
pub fn required_string(row: &Value, key: &str) -> Outcome<String> {
    row.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| invalid_column(key))
}

/// `requiredNumberColumn`.
pub fn required_number(row: &Value, key: &str) -> Outcome<f64> {
    row.get(key).and_then(Value::as_f64).ok_or_else(|| invalid_column(key))
}

/// `optionalStringColumn`.
pub fn optional_string(row: &Value, key: &str) -> Outcome<Option<String>> {
    match row.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        _ => Err(invalid_column(key)),
    }
}

/// `optionalNumberColumn`.
pub fn optional_number(row: &Value, key: &str) -> Outcome<Option<f64>> {
    match row.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => Ok(number.as_f64()),
        _ => Err(invalid_column(key)),
    }
}

fn invalid_column(key: &str) -> Failure {
    Failure::text(format!("Invalid SQLite column {key}."))
}
