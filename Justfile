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

# Launch the terminal client in a separate terminal.
tui url="http://127.0.0.1:8080" token_file="data/operator.token":
    @cargo run --locked -- tui {{quote(url)}} {{quote(token_file)}}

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
