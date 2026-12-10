use crate::dav::{Failure, Head, List, LiveFile};
use crate::live::file::Storage;
use async_trait::async_trait;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub phase: &'static str,
    pub can_edit: bool,
}

pub type StatusListener = Arc<dyn Fn(Status) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TryLive {
    Live,
    Changed,
    Reload,
}

#[async_trait]
pub trait LiveDav: Send + Sync {
    async fn search(&self) -> Result<List, Failure>;
    async fn get(&self, path: &str, max_bytes: usize) -> Result<LiveFile, Failure>;
    async fn head(&self, path: &str) -> Result<Head, Failure>;
    async fn put(&self, path: &str, text: &str, if_match: Option<&str>) -> Result<String, Failure>;
}

#[async_trait]
pub trait AppPage: Send + Sync {
    fn load(&self, html: &str, storage: &Storage, restore: Option<&str>);
    async fn dump(&self) -> Option<Storage>;
    async fn editing(&self) -> bool;
    async fn try_live(&self, next: &Storage, previous: &Storage) -> TryLive;
    async fn ui_state(&self) -> Option<String>;
}

#[async_trait]
pub trait DocPage: Send + Sync {
    async fn load(&self, text: &str, editable: bool, title: &str) -> Result<(), Failure>;
    async fn remote(&self, text: &str) -> Result<(), Failure>;
    async fn serialize(&self) -> Result<Option<String>, Failure>;
}

#[async_trait]
pub trait Session: Send + Sync {
    async fn start(&self);
    async fn flush(&self);
    async fn dispose(&self);
}

#[async_trait]
impl LiveDav for crate::dav::Dav {
    async fn search(&self) -> Result<List, Failure> {
        crate::dav::Dav::search(self).await
    }

    async fn get(&self, path: &str, max_bytes: usize) -> Result<LiveFile, Failure> {
        crate::dav::Dav::get(self, path, max_bytes).await
    }

    async fn head(&self, path: &str) -> Result<Head, Failure> {
        crate::dav::Dav::head(self, path).await
    }

    async fn put(&self, path: &str, text: &str, if_match: Option<&str>) -> Result<String, Failure> {
        crate::dav::Dav::put(self, path, text, if_match).await
    }
}
