use codebot_bridge::server::Registry;
use codebot_bridge::sidecar;

#[tokio::main]
async fn main() {
    sidecar::init_logging();
    let mut registry = Registry::with_builtin();
    codebot_catalog::endpoints::register(&mut registry);
    sidecar::run(registry, async {}).await
}
