//! The relay ingress in Rust (`src/main/signal-ingress.ts`, the messaging part): the websocket to the CodeBot
//! signal service that carries the Slack, Discord and Telegram deliveries of the relay connections, the Telegram
//! Bot API calls, the Telegram files and the Discord API proxy. The account (tickets, queue key, proxy settings)
//! stays with the app: [`account::RelayAccount`].
pub mod account;
pub mod gateways;
pub mod ingress;
pub mod protocol;

pub use account::{Bootstrap, HostAccess, RelayAccount, RouteTicket};
pub use ingress::{
    ChangeListener, DeliveryHandler, IngressChange, IngressSnapshot, RelayIngress, RelayTimings,
    WeakRelayIngress,
};
