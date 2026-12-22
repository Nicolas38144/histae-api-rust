fn main() -> std::process::ExitCode {
    histae_api_rust::app::run_binary(start())
}

async fn start() -> std::process::ExitCode {
    histae_api_rust::app::binary_main(histae_api_rust::app::Component::Maintenance).await
}
