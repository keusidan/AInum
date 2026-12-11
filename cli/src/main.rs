//! `arce`: ARCE.AI in the terminal. The commands live in [`arce::cli`].

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    std::process::exit(arce::cli::main_entry().await);
}
