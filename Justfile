test:
    @cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
    @python3 -m unittest discover -s scripts/probes -p 'test_*.py'
    @cargo llvm-cov --workspace --locked --html --color auto --no-cfg-coverage
    @cargo llvm-cov report --summary-only
