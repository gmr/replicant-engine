use replicant_engine::{
    inference::{Profile, Provider, Request, Script, ScriptedProvider},
    policy, probe,
    seed::{Creator, Seed},
};
use std::{path::Path, time::Duration};
use tokio_util::sync::CancellationToken;

#[global_allocator]
static ALLOCATOR: replicant_engine::pdf_text::CappedAllocator =
    replicant_engine::pdf_text::CappedAllocator;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    // `--verbose` prints progress lines (codes, IDs, counts) on stdout.
    if args.iter().any(|a| a == "--verbose") {
        args.retain(|a| a != "--verbose");
        replicant_engine::verbose::enable();
    }
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        // Internal: the daemon starts this to read one PDF with a heap limit.
        ["pdf-text", memory_bytes] => {
            std::process::exit(replicant_engine::pdf_text::child(memory_bytes.parse()?));
        }
        ["backup-key", path] => {
            replicant_engine::continuity::create_backup_key(Path::new(path))?;
            println!("Backup key created. Store it separately from archives and reasoning.key.");
        }
        ["backup", directory, life_id, archive, key] => {
            use replicant_engine::continuity::{Principal, Role, Store};
            let store = Store::open(Path::new(directory)).await?;
            let operator = Principal {
                actor_id: "local-operator".into(),
                display_name: "Local operator".into(),
                role: Role::Operator,
                life_scope: "*".into(),
            };
            let result = store
                .backup_life(&operator, life_id, Path::new(archive), Path::new(key))
                .await?;
            store.close().await;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        ["purge", directory, life] => {
            use replicant_engine::continuity::{Principal, Role, Store};
            let store = Store::open(Path::new(directory)).await?;
            let operator = Principal {
                actor_id: "local-operator".into(),
                display_name: "Local operator".into(),
                role: Role::Operator,
                life_scope: "*".into(),
            };
            let id = store.purge_life(&operator, life).await?;
            store.close().await;
            println!("Purged {id}.");
        }
        ["restore", archive, key, reasoning_key, new_directory] => {
            let result = replicant_engine::continuity::restore_backup(
                Path::new(archive),
                Path::new(key),
                Path::new(reasoning_key),
                Path::new(new_directory),
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        ["reading-demo", directory, address] => {
            replicant_engine::reading_demo::run(Path::new(directory), address.parse()?).await?;
        }
        ["init", directory, token_file] => {
            let store = replicant_engine::continuity::Store::open(Path::new(directory)).await?;
            let principal = replicant_engine::continuity::Principal {
                actor_id: "creator".into(),
                display_name: "Creator".into(),
                role: replicant_engine::continuity::Role::Operator,
                life_scope: "*".into(),
            };
            write_credential(&store, &principal, Path::new(token_file)).await?;
            println!("Operator credential written. Keep the token file private.");
        }
        ["credential", directory, role, scope, actor, token_file] => {
            use replicant_engine::continuity::{Principal, Role, Store};
            let role = match *role {
                "operator" => Role::Operator,
                "participant" => Role::Participant,
                "agent" => Role::Agent,
                "observer" => Role::Observer,
                "reasoning" => Role::Reasoning,
                _ => return Err("unknown role".into()),
            };
            let store = Store::open(Path::new(directory)).await?;
            write_credential(
                &store,
                &Principal {
                    actor_id: actor.to_string(),
                    display_name: actor.to_string(),
                    role,
                    life_scope: scope.to_string(),
                },
                Path::new(token_file),
            )
            .await?;
            println!("Scoped credential written. Restart the daemon to use it.");
        }
        ["serve", directory, address] | ["serve", directory, address, _] => {
            let delay = args
                .get(3)
                .map(|s| s.parse::<u64>())
                .transpose()?
                .unwrap_or(1000);
            if delay > 60000 {
                return Err("scripted delay must be at most 60000 ms".into());
            }
            let store = replicant_engine::continuity::Store::open(Path::new(directory)).await?;
            replicant_engine::daemon::serve(store, address.parse()?, Duration::from_millis(delay))
                .await?;
        }
        ["tui", url, token_file] => {
            let url = url.to_string();
            let path = Path::new(token_file).to_path_buf();
            tokio::task::spawn_blocking(move || {
                replicant_engine::tui::run(&url, &path).map_err(|e| e.to_string())
            })
            .await?
            .map_err(std::io::Error::other)?;
        }
        ["transcript", life] | ["transcript", life, _] | ["transcript", life, _, _] => {
            let url = args.get(2).map_or("http://127.0.0.1:8080", String::as_str);
            let token = args.get(3).map_or("data/operator.token", String::as_str);
            let mut output = std::io::stdout().lock();
            use std::io::Write;
            match replicant_engine::transcript::write_transcript(
                life,
                url,
                Path::new(token),
                &mut output,
            )
            .await
            {
                Err(replicant_engine::transcript::TranscriptError::Io(error))
                    if error.kind() == std::io::ErrorKind::BrokenPipe => {}
                result => {
                    result?;
                    if let Err(error) = output.flush()
                        && error.kind() != std::io::ErrorKind::BrokenPipe
                    {
                        return Err(error.into());
                    }
                }
            }
        }
        ["config-check", path] => {
            let config = replicant_engine::config::EngineConfig::read(Path::new(path))?;
            println!("{}", serde_json::to_string_pretty(&config)?);
        }
        ["seed-check", path] => {
            let source = std::fs::read_to_string(path)?;
            let timezone = iana_time_zone::get_timezone()?;
            let seed = Seed::parse(&source, &timezone)?;
            println!(
                "valid seed; sha256={}; mapping_version={}",
                seed.digest(),
                seed.personality().mapping_version
            );
        }
        ["graph-probe", path] => {
            let path = Path::new(path).to_path_buf();
            let report = tokio::task::spawn_blocking(move || probe::graph_probe(&path)).await??;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        ["demo"] => {
            let seed = Seed::parse(include_str!("../examples/mara.toml"), "UTC")?;
            let creator = Creator {
                id: "human-creator".into(),
                display_name: "Creator".into(),
            };
            let prompt = serde_json::to_string(&seed.visible_identity(&creator)?)?;
            let provider = ScriptedProvider::new([Script {
                life_id: "mara".into(), prompt: prompt.clone(), delay: Duration::ZERO,
                output: r#"{"action":{"kind":"wait"},"note":"No new experience to act on.","next_wake_seconds":null}"#.into(),
            }]);
            let response = provider
                .generate(
                    Request {
                        life_id: "mara".into(),
                        epoch: 0,
                        prompt,
                        profile: Profile {
                            model: "scripted".into(),
                            revision: "fixture-v1".into(),
                            template_version: "identity-v1".into(),
                            temperature: 0.0,
                            seed: 0,
                            context_tokens: 4096,
                            max_output_tokens: 512,
                            timeout_ms: 1000,
                        },
                    },
                    CancellationToken::new(),
                )
                .await?;
            let proposal = policy::Proposal {
                action_id: "demo-1".into(),
                life_id: response.life_id,
                actor_id: "mara".into(),
                epoch: response.epoch,
                action: response.decision.action,
            };
            let context = policy::Context {
                life_id: "mara".into(),
                actor_id: "mara".into(),
                epoch: 0,
                running: true,
                evaluator_available: true,
                allowed_actions: [policy::ActionKind::Wait].into(),
                allowed_recipients: Default::default(),
                blocked_recipients: Default::default(),
                evidence_ids: Default::default(),
                disclosure_allowed: true,
                humanity_risk: policy::Risk::Clear,
                person_risk: policy::Risk::Clear,
                imminent_danger: false,
                permitted_protection_available: false,
                required_action: None,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&policy::evaluate(&proposal, &context).audit)?
            );
        }
        [] | ["--help"] => println!(
            "replicant-engine\n  backup-key <new-key-file>\n  backup <stopped-data-dir> <paused-life-id> <new-archive> <backup-key>\n  restore <archive> <backup-key> <reasoning-key> <new-data-dir>\n  purge <stopped-data-dir> <name-or-life-id>\n  reading-demo <new-demo-directory> <loopback-address:port>\n  init <data-dir> <new-token-file>\n  serve <data-dir> <loopback-address:port> [scripted-delay-ms] [--verbose]\n  tui <http://127.0.0.1:port> <token-file>\n  transcript <name-or-life-id> [url] [token-file]\n  credential <data-dir> <role> <comma-separated-life-ids-or-*> <actor-id> <new-token-file>\n  config-check <engine.toml>\n  seed-check <seed.toml>\n  demo\n  graph-probe <new-directory>"
        ),
        _ => return Err("unknown command; use --help".into()),
    }
    Ok(())
}

async fn write_credential(
    store: &replicant_engine::continuity::Store,
    principal: &replicant_engine::continuity::Principal,
    path: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let token = store.issue_credential(principal).await?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    Ok(())
}
