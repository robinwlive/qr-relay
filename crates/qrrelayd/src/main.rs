//! qrrelayd 命令行入口。

use qrrelayd::{run, Args};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    run(Args::parse()).await
}
