# How to build and run

## One-time setup (a fresh clone)

The native Rust engine is exposed to Python through the `spiderlily` package
(PyO3 + maturin). Building it requires the venv to exist first:

```bash
python -m venv .venv
source .venv/bin/activate        # bash / zsh
. .venv/bin/activate.fish        # fish
pip install -U "maturin>=1"
(cd crates/spiderlily-py && maturin develop --release)  # builds native .so into the venv (editable)
pip install -U rich              # only needed for the Rich TUI
```

`maturin develop` wires the repo's `crates/spiderlily-py/python/spiderlily`
package in as an *editable* install, so the Python code you edit in the tree
is what runs — no re-install needed after changing `.py` files.

## Run the terminal UI

```bash
# bash / zsh
source .venv/bin/activate
python -m spiderlily.tui

# fish
. .venv/bin/activate.fish
python -m spiderlily.tui

# or, no activation needed — call the venv interpreter directly:
.venv/bin/python -m spiderlily.tui
```

If `python -m spiderlily.tui` says `No module named 'spiderlily'`, you're on
the **system** Python, not the venv's. Activate the venv (above) or use
`.venv/bin/python`. The module lives inside the repo and is only on
`sys.path` through the editable install.

## Run the Rust CLI (no Python)

```bash
cargo run -p spiderlily-cli -- serve          # stdio JSON server
cargo run -p spiderlily-cli -- tui            # alt-screen TUI (secondary)
```

## Test gates (what CI runs)

```bash
cargo test --workspace                                  # 139 rust tests
cargo clippy --workspace --all-targets -- -D warnings   # clippy clean
.venv/bin/python -m pytest crates/spiderlily-py/tests -q # 82 python tests (incl. TUI)
.venv/bin/python -m pytest tools/lily-audit/tests -q     # 3 audit tests
.venv/bin/python -m pytest tools/pack-forge -q           # 38 pack-forge tests
```
