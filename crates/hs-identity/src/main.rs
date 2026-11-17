use std::io::BufRead;

use anyhow::Context;
use clap::{Parser, Subcommand};
use hs_api_types::v1::{CreateUserRequest, Role};
use hs_identity::{api, store, Config};

#[derive(Parser)]
#[command(about = "homeSystem identity service")]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP service (default).
    Serve,
    /// Manage users from the command line (e.g. to create the first admin).
    #[command(subcommand)]
    User(UserCommand),
}

#[derive(Subcommand)]
enum UserCommand {
    /// Create a user. The password is read from HS_PASSWORD or the first line of stdin.
    Add {
        username: String,
        #[arg(long, default_value = "member", value_parser = parse_role)]
        role: Role,
        #[arg(long)]
        display_name: Option<String>,
    },
}

fn parse_role(s: &str) -> Result<Role, String> {
    s.parse()
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    hs_core::telemetry::init("identity");
    let cli = Cli::parse();
    let config: Config = hs_core::load_config("identity")?;
    let state = hs_identity::init(&config).await?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => {
            let users = store::count_users(&state.db).await?;
            if users == 0 {
                tracing::warn!(
                    "no users yet: create an admin with `hs-identity user add <name> --role admin`"
                );
            }
            hs_core::serve::serve(hs_identity::router(state), &config.listen).await
        }
        Command::User(UserCommand::Add {
            username,
            role,
            display_name,
        }) => {
            let password = match std::env::var("HS_PASSWORD") {
                Ok(pw) => pw,
                Err(_) => {
                    eprintln!("password:");
                    let mut line = String::new();
                    std::io::stdin()
                        .lock()
                        .read_line(&mut line)
                        .context("reading password from stdin")?;
                    line.trim_end_matches(['\r', '\n']).to_owned()
                }
            };
            let user = api::create_user_inner(
                &state,
                CreateUserRequest {
                    username,
                    display_name,
                    password,
                    role,
                },
            )
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("created {} ({}) as {:?}", user.username, user.id, user.role);
            Ok(())
        }
    }
}
