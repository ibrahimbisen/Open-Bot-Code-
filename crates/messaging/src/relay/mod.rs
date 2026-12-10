//! The relay ingress in Rust (`src/main/signal-ingress.ts`): the one websocket of this host to the CodeBot signal
//! service. It carries the Slack, Discord and Telegram deliveries of the relay connections, the Telegram Bot API
//! calls, the Telegram files, the Discord API proxy, and the webhook and GitHub deliveries of this host. The account
//! (tickets, queue key, proxy settings) stays with the app: [`account::RelayAccount`].
pub mod account;
pub mod gateways;
pub mod ingress;
pub mod protocol;

pub use account::{Bootstrap, HostAccess, RelayAccount, RouteTicket};
pub use ingress::{
    ChangeListener, DeliveryHandler, GithubDelivery, GithubHandler, IngressChange, IngressSnapshot,
    RelayIngress, RelayTimings, WeakRelayIngress, WebhookDelivery, WebhookHandler,
};
