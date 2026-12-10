//! The group `hostBorrow`: the sharing rule of this computer (`src/main/host-borrow-service.ts`, [`service`]), its
//! file (`codebot-host-borrow-v1.json`, [`file`]), the contract values ([`contract`]) and the app channels
//! (`src/main/ipc/host-borrow-handlers.ts`, [`handlers`]). Owner: SRV1-B.
pub mod contract;
pub mod file;
pub mod handlers;
pub mod service;

pub use file::HOST_BORROW_PREFERENCE_FILE;
pub use service::{HostBorrowConfig, HostBorrowService, Member};
