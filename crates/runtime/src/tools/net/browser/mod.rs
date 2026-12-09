//! The `codebot_browser` tools (stream RT-NET2): the browser, Vault and takeover tools of the CodeBot tool router.
//!
//! | Part | Module | TypeScript |
//! |---|---|---|
//! | JS values (undefined, key order, `Object.prototype` lookups) | [`js`] | the JS semantics the files below rely on |
//! | The repair of model arguments | [`repair`] | `browser-tool-input.ts` |
//! | The tool and `run_script` step schemas, zod 4.6.7 issues and messages | [`schema`] | `browser-tools.ts` |
//! | The `codebot_browser` branch of the router, its ports, the primer | [`router`] | `CodeBotToolRouter.handle`, `#withBrowserPrimer`, `#channelBrowserRefusal`, `#chromeRequesters`, `#requestedByPerson` |
//! | The person's own Chrome | [`client`] | `client-browser-tools.ts` |
//! | The screenshot file | [`screenshot`] | `browser-screenshot-file.ts` |
//! | The takeovers and Vault flows over the RT-A2 attention registry | [`attention`] | `AttentionRegistry` (`surfaceBrowserTakeover`, Vault, `cardVault`) |

pub mod attention;
pub mod client;
pub mod js;
pub mod repair;
pub mod router;
pub mod schema;
pub mod screenshot;
