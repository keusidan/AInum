//! `ainum`: one install for ARCE.AI. For now it runs the same commands as `arce`.

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    std::process::exit(arce::cli::main_entry().await);
}
