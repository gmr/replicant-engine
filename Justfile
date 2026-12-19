test:
    @cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
    @python3 -m unittest discover -s scripts/probes -p 'test_*.py'
    @cargo llvm-cov --workspace --locked --html --color auto --no-cfg-coverage
    @cargo llvm-cov report --summary-only

# Compile the workspace using the locked dependencies.
compile:
    @cargo build --workspace --locked

# Validate an engine configuration and print its effective limits.
config-check path="examples/engine.toml":
    @cargo run --locked -- config-check {{quote(path)}}

# Initialize the local store and create a new private operator token (run once).
initialize data_dir="data/engine" token_file="data/operator.token":
    @mkdir -p {{quote(parent_directory(absolute_path(token_file)))}}
    @cargo run --locked -- init {{quote(data_dir)}} {{quote(token_file)}}

# Run the daemon in the foreground; Ctrl-C stops it.
daemon data_dir="data/engine" address="127.0.0.1:8080" delay_ms="2000":
    @cargo run --locked -- serve {{quote(data_dir)}} {{quote(address)}} {{quote(delay_ms)}}

# Run the daemon with progress lines (codes, IDs, counts only) on stdout.
daemon-verbose data_dir="data/engine" address="127.0.0.1:8080" delay_ms="2000":
    @cargo run --locked -- serve {{quote(data_dir)}} {{quote(address)}} {{quote(delay_ms)}} --verbose

# Stop the daemon after its current operation, without starting another one.
shutdown url="http://127.0.0.1:8080" token_file="data/operator.token":
    #!/usr/bin/env bash
    set -euo pipefail
    curl -fsS -X POST -H @- {{quote(url)}}/v1/host/shutdown <<<"Authorization: Bearer $(cat {{quote(token_file)}})" > /dev/null
    echo "Waiting for the current operation to finish. Ctrl-C in the daemon terminal stops it now."
    while curl -fs {{quote(url)}}/v1/health > /dev/null; do sleep 1; done
    echo "The daemon has stopped."

# Launch the terminal client in a separate terminal.
tui url="http://127.0.0.1:8080" token_file="data/operator.token":
    @cargo run --locked -- tui {{quote(url)}} {{quote(token_file)}}

# Remove a life's tiredness and wake it if it sleeps. The daemon must be running.
refresh name="Mara" url="http://127.0.0.1:8080" token_file="data/operator.token":
    #!/usr/bin/env bash
    set -euo pipefail
    auth="Authorization: Bearer $(cat {{quote(token_file)}})"
    id=$(curl -fsS -H @- {{quote(url)}}/v1/replicants <<<"$auth" | jq -er --arg name {{quote(name)}} '[.[] | select((.name | ascii_downcase) == ($name | ascii_downcase) or .id == $name)] | if length == 1 then .[0].id else error("expected one matching life") end')
    curl -fsS -X POST -H @- -H "Idempotency-Key: $(uuidgen)" {{quote(url)}}/v1/replicants/"$id"/refresh <<<"$auth" > /dev/null
    echo {{quote(name)}} is rested and awake.

# Pause a life: it stops acting until resumed. The daemon must be running.
pause name="Mara" url="http://127.0.0.1:8080" token_file="data/operator.token": (_lifecycle "pause" name url token_file)

# Resume a paused life. The daemon must be running.
resume name="Mara" url="http://127.0.0.1:8080" token_file="data/operator.token": (_lifecycle "resume" name url token_file)

[private]
_lifecycle action name url token_file:
    #!/usr/bin/env bash
    set -euo pipefail
    auth="Authorization: Bearer $(cat {{quote(token_file)}})"
    id=$(curl -fsS -H @- {{quote(url)}}/v1/replicants <<<"$auth" | jq -er --arg name {{quote(name)}} '[.[] | select((.name | ascii_downcase) == ($name | ascii_downcase) or .id == $name)] | if length == 1 then .[0].id else error("expected one matching life") end')
    curl -fsS -X POST -H @- -H "Idempotency-Key: $(uuidgen)" {{quote(url)}}/v1/replicants/"$id"/{{action}} <<<"$auth" | jq -r '"\(.name) is \(.status)."'

# Print the creator conversation from the running daemon.
transcript life url="http://127.0.0.1:8080" token_file="data/operator.token":
    @cargo run --locked -- transcript {{quote(life)}} {{quote(url)}} {{quote(token_file)}}

# Start a separate scripted M2 demo; existing demo directories resume safely.
demo data_dir="data/reading-demo" address="127.0.0.1:8081":
    @cargo run --locked -- reading-demo {{quote(data_dir)}} {{quote(address)}}

# Inspect the running demo through its scoped HTTP API.
demo-tui data_dir="data/reading-demo" url="http://127.0.0.1:8081":
    @cargo run --locked -- tui {{quote(url)}} {{quote(data_dir / "operator.token")}}

# Run disposable scripted acceptance demonstrations without models or API keys.
acceptance:
    @cargo run --locked --example reading-continuity
    @cargo run --locked --example sleep-interruption
    @cargo run --locked --example sleep-review
    @cargo run --locked --example dream
    @cargo run --locked --example dream-writing
    @cargo run --locked --example development
    @cargo run --locked --example drives
    @cargo run --locked --example backup-restore
    @cargo run --locked --example contact-boundaries
    @cargo run --locked --example contact-muting
    @cargo run --locked --example introductions
    @cargo run --locked --example peer-messaging
    @cargo run --locked --example snapshot-sharing
    @cargo run --locked --example relationships

# Create a separate encryption key for per-life backups; never overwrites.
backup-key key_file:
    @cargo run --locked -- backup-key {{quote(key_file)}}

# Pause the life and stop the daemon first. Archive one life, excluding credentials.
backup life_id archive key_file data_dir="data/engine":
    @cargo run --locked -- backup {{quote(data_dir)}} {{quote(life_id)}} {{quote(archive)}} {{quote(key_file)}}

# Stop the daemon first. Erase one life and its host rows from disk; cannot be undone.
[confirm("Erase this life from disk? It cannot be undone. [y/N]")]
purge name data_dir="data/engine":
    @cargo run --locked -- purge {{quote(data_dir)}} {{quote(name)}}

# Restore into a new store, paused and without source grants or old credentials.
restore archive key_file reasoning_key new_data_dir:
    @cargo run --locked -- restore {{quote(archive)}} {{quote(key_file)}} {{quote(reasoning_key)}} {{quote(new_data_dir)}}

# Build the pinned local MLX worker (requires the Xcode Metal Toolchain).
mlx-worker:
    @swift build -c release --package-path scripts/probes/swift-mlx --product ReplicantMLXWorker

# Opt-in synthetic live transport check; never part of offline acceptance.
live-probe config:
    @cargo run --locked --example live-provider -- {{quote(config)}}

# Opt-in live first-wake and pause-fence test in disposable life stores.
live-continuity config:
    @cargo run --locked --example live-continuity -- {{quote(config)}}

# Build the separately configured local retrieval encoder.
embedding-worker:
    swift build -c release --package-path scripts/probes/swift-mlx --product ReplicantEmbeddingWorker

# Opt-in synthetic encoder probe; no daemon store or search index is opened.
live-embedding config:
    cargo run --locked --example live-embedding -- {{quote(config)}}

# Verify and prepare a pinned public retrieval fixture; output must not exist.
prepare-retrieval archive output:
    python3 scripts/probes/prepare_scifact.py {{quote(archive)}} {{quote(output)}}

# Opt-in live encoder and persisted index evaluation, independent of life stores.
live-retrieval config fixture:
    cargo run --release --locked --example retrieval-benchmark -- {{quote(config)}} {{quote(fixture)}}

# Opt-in live encoder with disposable life-store publication/revocation/restart checks.
live-semantic config:
    cargo run --release --locked --example live-semantic -- {{quote(config)}}

# Opt-in wall-clock daemon measurements in a new disposable output directory.
operations-fixture lives seconds output:
    cargo run --release --locked --example operations -- fixture {{quote(lives)}} {{quote(seconds)}} {{quote(output)}}

# Requires explicit local_worker configuration; never falls back to scripted inference.
operations-live config lives seconds output:
    cargo run --release --locked --example operations -- live {{quote(config)}} {{quote(lives)}} {{quote(seconds)}} {{quote(output)}}
