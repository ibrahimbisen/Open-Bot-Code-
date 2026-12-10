//! The account of the app (`central-auth-manager.ts`, `account-service-settings.ts`, `account-service-access.ts`,
//! `company-sign-in-browser.ts`, `loopback-callback-server.ts`, `mobile-connect-host.ts` and
//! `ipc/account-handlers.ts`): the sign-in to the account service, the stored session, the account's profile and
//! the `auth:*` app channels.
pub mod errors;
pub mod http;
pub mod js;
pub mod records;
pub mod texts;
